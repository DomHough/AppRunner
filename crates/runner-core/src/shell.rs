//! One-off interactive terminals: a shell opened in an app folder where the user
//! can type a command (a migration, an install). Unlike launch configurations they
//! are never persisted or restored; closing one (or the launcher) kills its process tree.

use crate::job::Job;
use anyhow::{anyhow, Result};
use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};

/// Receives terminal output and exit notifications.
pub trait ShellSink: Send + Sync + 'static {
    fn output(&self, id: &str, data: &str);
    fn exit(&self, id: &str);
}

struct Session {
    generation: uuid::Uuid,
    #[cfg(unix)]
    pid: Option<u32>,
    writer: Box<dyn Write + Send>,
    master: Box<dyn MasterPty + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    _job: Option<Job>,
}

#[derive(Clone)]
pub struct ShellManager {
    sessions: Arc<Mutex<HashMap<String, Session>>>,
    sink: Arc<dyn ShellSink>,
}

fn shell_command() -> CommandBuilder {
    if cfg!(windows) {
        let mut c = CommandBuilder::new("powershell.exe");
        c.arg("-NoLogo");
        c
    } else {
        CommandBuilder::new("sh")
    }
}

impl ShellManager {
    pub fn new(sink: Arc<dyn ShellSink>) -> Self {
        Self {
            sessions: Arc::default(),
            sink,
        }
    }

    /// Opens a shell in `cwd` under the given id.
    pub fn open(&self, id: &str, cwd: &Path, rows: u16, cols: u16) -> Result<()> {
        let mut sessions = self.sessions.lock().unwrap();
        if sessions.contains_key(id) {
            return Err(anyhow!("terminal already open"));
        }
        if !cwd.is_dir() {
            return Err(anyhow!("folder not found: {}", cwd.display()));
        }
        let pair = native_pty_system().openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })?;
        let mut cmd = shell_command();
        cmd.env("PATH", crate::login_path::path());
        cmd.cwd(cwd);
        let mut reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;
        let mut child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| anyhow!("could not start shell: {e}"))?;
        drop(pair.slave);
        let killer = child.clone_killer();
        #[cfg(windows)]
        let job = Job::adopt(child.as_raw_handle());
        #[cfg(not(windows))]
        let job: Option<Job> = None;
        let generation = uuid::Uuid::new_v4();
        sessions.insert(
            id.to_string(),
            Session {
                generation,
                #[cfg(unix)]
                pid: child.process_id(),
                writer,
                master: pair.master,
                killer,
                _job: job,
            },
        );

        let (m, id) = (self.clone(), id.to_string());
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            let mut carry: Vec<u8> = Vec::new();
            loop {
                let n = match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                carry.extend_from_slice(&buf[..n]);
                // keep a trailing partial UTF-8 sequence for the next read
                let valid = match std::str::from_utf8(&carry) {
                    Ok(_) => carry.len(),
                    Err(e) if e.error_len().is_none() => e.valid_up_to(),
                    Err(_) => carry.len(),
                };
                let text = String::from_utf8_lossy(&carry[..valid]).into_owned();
                carry.drain(..valid);
                if !text.is_empty() {
                    m.sink.output(&id, &text);
                }
            }
            let _ = child.wait();
            let mut sessions = m.sessions.lock().unwrap();
            if sessions
                .get(&id)
                .is_some_and(|s| s.generation == generation)
            {
                sessions.remove(&id);
                drop(sessions);
                m.sink.exit(&id);
            }
        });
        Ok(())
    }

    pub fn write(&self, id: &str, data: &str) -> Result<()> {
        let mut g = self.sessions.lock().unwrap();
        let s = g.get_mut(id).ok_or_else(|| anyhow!("terminal closed"))?;
        s.writer.write_all(data.as_bytes())?;
        s.writer.flush()?;
        Ok(())
    }

    pub fn resize(&self, id: &str, rows: u16, cols: u16) {
        if let Some(s) = self.sessions.lock().unwrap().get(id) {
            let _ = s.master.resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            });
        }
    }

    pub fn is_open(&self, id: &str) -> bool {
        self.sessions.lock().unwrap().contains_key(id)
    }

    /// Kills the shell and everything it started.
    pub fn close(&self, id: &str) {
        let s = self.sessions.lock().unwrap().remove(id);
        if let Some(mut s) = s {
            #[cfg(unix)]
            {
                if let Some(group) = s.master.process_group_leader() {
                    crate::process::kill_tree(group as u32);
                }
                if let Some(pid) = s.pid {
                    crate::process::kill_tree(pid);
                }
            }
            let _ = s.killer.kill();
            // dropping the session closes the job object, which kills the process tree
        }
    }

    pub fn close_all(&self) {
        let ids: Vec<String> = self.sessions.lock().unwrap().keys().cloned().collect();
        for id in ids {
            self.close(&id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    struct Chan(Mutex<mpsc::Sender<String>>);
    impl ShellSink for Chan {
        fn output(&self, _id: &str, data: &str) {
            let _ = self.0.lock().unwrap().send(data.to_string());
        }
        fn exit(&self, _id: &str) {
            let _ = self.0.lock().unwrap().send("<exit>".into());
        }
    }

    #[cfg(unix)]
    #[test]
    fn closing_shell_stops_its_foreground_command() {
        let (tx, _rx) = mpsc::channel();
        let m = ShellManager::new(Arc::new(Chan(Mutex::new(tx))));
        let dir = tempfile::tempdir().unwrap();
        m.open("interactive", dir.path(), 24, 80).unwrap();
        m.write(
            "interactive",
            "sh -c 'trap \"\" HUP INT; touch started; sleep 1; touch survived'\n",
        )
        .unwrap();
        let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !dir.path().join("started").exists() && std::time::Instant::now() < end {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        m.close("interactive");
        assert!(dir.path().join("started").exists());
        std::thread::sleep(std::time::Duration::from_millis(1200));
        assert!(!dir.path().join("survived").exists());
    }

    #[test]
    fn runs_a_typed_command_and_closes() {
        let (tx, rx) = mpsc::channel();
        let m = ShellManager::new(Arc::new(Chan(Mutex::new(tx))));
        let dir = std::env::temp_dir();
        m.open("t1", &dir, 24, 80).unwrap();
        let echo = if cfg!(windows) {
            "Write-Output (6*7)\r"
        } else {
            "echo $((6*7))\n"
        };
        m.write("t1", echo).unwrap();
        let mut seen = String::new();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !seen.contains("42") && std::time::Instant::now() < deadline {
            if let Ok(s) = rx.recv_timeout(std::time::Duration::from_millis(200)) {
                // ConPTY asks for the cursor position and waits; a real terminal (xterm.js) answers.
                if s.contains("\x1b[6n") {
                    m.write("t1", "\x1b[1;1R").unwrap();
                }
                seen.push_str(&s);
            }
        }
        assert!(seen.contains("42"), "no output: {seen:?}");
        m.close("t1");
        assert!(!m.is_open("t1"));
    }
}
