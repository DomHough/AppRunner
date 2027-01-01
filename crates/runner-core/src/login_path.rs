//! The user's terminal `PATH`. Apps opened from Finder or a desktop menu get only the
//! system default, which lacks Homebrew, nvm and similar tools.

use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(unix)]
use std::sync::OnceLock;

static ENABLED: AtomicBool = AtomicBool::new(false);
#[cfg(unix)]
static RESOLVED: OnceLock<String> = OnceLock::new();

/// Starts reading the login shell's `PATH` in the background, since shell startup files can
/// take seconds. Does nothing when started from a terminal, whose `PATH` is already right.
pub fn prefetch() {
    if cfg!(unix) && std::env::var_os("TERM").is_none() {
        ENABLED.store(true, Ordering::Release);
        std::thread::spawn(path);
    }
}

/// `PATH` for child processes. Waits for a lookup in progress; falls back to our own `PATH`.
pub fn path() -> String {
    let inherited = || std::env::var("PATH").unwrap_or_default();
    #[cfg(unix)]
    if ENABLED.load(Ordering::Acquire) {
        return RESOLVED
            .get_or_init(|| {
                let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
                match unix::shell_path(&shell, std::time::Duration::from_secs(20)) {
                    Some(found) => merge(&found, &inherited()),
                    None => inherited(),
                }
            })
            .clone();
    }
    inherited()
}

/// Entries of `first`, then those only in `second`.
#[cfg(unix)]
fn merge(first: &str, second: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for entry in first.split(':').chain(second.split(':')) {
        if !entry.is_empty() && !out.contains(&entry) {
            out.push(entry);
        }
    }
    out.join(":")
}

#[cfg(unix)]
mod unix {
    use std::io::Read;
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    const START: &str = "__APPRUNNER_PATH_START__";
    const END: &str = "__APPRUNNER_PATH_END__";

    /// Interactive as well as login: nvm and others are usually set up in `.zshrc` or `.bashrc`.
    pub fn shell_path(shell: &str, timeout: Duration) -> Option<String> {
        let mut cmd = Command::new(shell);
        cmd.args(["-l", "-i", "-c"])
            .arg(format!("printf '%s' {START} \"$PATH\" {END}"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        // A session of its own: no terminal to take over, and one group to clean up.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = cmd.spawn().ok()?;
        let mut stdout = child.stdout.take()?;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = [0; 4096];
            while let Ok(n @ 1..) = stdout.read(&mut buf) {
                if tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        // Read up to the marker, not end of file: a startup file may leave a daemon holding stdout.
        let until = Instant::now() + timeout;
        let mut out = Vec::new();
        let mut found = None;
        while found.is_none() {
            match rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(chunk) => out.extend(chunk),
                Err(_) => break,
            }
            found = extract(&String::from_utf8_lossy(&out));
        }
        if found.is_none() {
            unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
        }
        std::thread::spawn(move || child.wait());
        found
    }

    fn extract(out: &str) -> Option<String> {
        let (_, rest) = out.split_once(START)?;
        let (path, _) = rest.split_once(END)?;
        (!path.is_empty()).then(|| path.to_string())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, Instant};

    fn fake_shell(dir: &std::path::Path, body: &str) -> String {
        let file = dir.join("shell");
        std::fs::write(&file, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        file.to_string_lossy().into_owned()
    }

    #[test]
    fn reads_path_despite_startup_noise_and_lingering_children() {
        let tmp = tempfile::tempdir().unwrap();
        // $4 is the command after -l -i -c
        let shell = fake_shell(
            tmp.path(),
            "echo welcome\nsleep 5 &\nPATH='/opt/my tools/bin:/usr/bin'\neval \"$4\"",
        );
        let started = Instant::now();
        let found = unix::shell_path(&shell, Duration::from_secs(4));
        assert_eq!(found.as_deref(), Some("/opt/my tools/bin:/usr/bin"));
        assert!(started.elapsed() < Duration::from_secs(4));
    }

    #[test]
    fn gives_up_on_a_hanging_or_missing_shell() {
        let tmp = tempfile::tempdir().unwrap();
        let shell = fake_shell(tmp.path(), "sleep 30");
        let started = Instant::now();
        assert_eq!(unix::shell_path(&shell, Duration::from_millis(300)), None);
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(
            unix::shell_path("/no/such/shell", Duration::from_secs(1)),
            None
        );
    }

    #[test]
    fn merge_keeps_shell_order_and_adds_missing_entries() {
        assert_eq!(merge("/a:/usr/bin", "/usr/bin:/b"), "/a:/usr/bin:/b");
    }
}
