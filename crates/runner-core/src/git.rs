//! Git status of an app folder: current branch and how it compares to its
//! upstream. Shells out to the `git` CLI; every call has a time limit and
//! never prompts, so a slow remote or a credential prompt cannot hang anything.

use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum GitState {
    /// The folder is inside a git work tree.
    Ok,
    /// The folder is not under git.
    NotRepo,
    /// No `git` executable on PATH.
    Missing,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitInfo {
    pub state: GitState,
    /// Branch name, or the short commit hash when HEAD is detached.
    pub branch: Option<String>,
    pub detached: bool,
    /// e.g. `origin/main`; `None` when the branch tracks nothing.
    pub upstream: Option<String>,
    /// Commits here that the upstream lacks.
    pub ahead: u32,
    /// Commits upstream that are not here yet.
    pub behind: u32,
    /// Uncommitted changes in the work tree.
    pub dirty: bool,
    /// A fetch was requested but failed or timed out (offline, auth...); counts may be stale.
    pub fetch_failed: bool,
}

impl GitInfo {
    fn empty(state: GitState) -> Self {
        GitInfo {
            state,
            branch: None,
            detached: false,
            upstream: None,
            ahead: 0,
            behind: 0,
            dirty: false,
            fetch_failed: false,
        }
    }
}

enum Out {
    Done {
        ok: bool,
        stdout: String,
        stderr: String,
    },
    NotFound,
    Timeout,
}

fn git(dir: &Path, args: &[&str], limit: Duration) -> Out {
    let mut c = Command::new("git");
    c.env("PATH", crate::login_path::path());
    c.arg("-C").arg(dir).args(args);
    c.env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = match c
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(ch) => ch,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Out::NotFound,
        Err(_) => {
            return Out::Done {
                ok: false,
                stdout: String::new(),
                stderr: String::new(),
            }
        }
    };
    // Drain stdout on a thread so a large output cannot block the child.
    fn drain<R: std::io::Read + Send + 'static>(
        mut pipe: Option<R>,
    ) -> std::thread::JoinHandle<std::io::Result<String>> {
        std::thread::spawn(move || {
            let mut s = String::new();
            if let Some(p) = pipe.as_mut() {
                std::io::Read::read_to_string(p, &mut s)?;
            }
            Ok(s)
        })
    }
    let reader = drain(child.stdout.take());
    let err_reader = drain(child.stderr.take());
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(st)) => {
                let (Ok(Ok(stdout)), Ok(Ok(stderr))) = (reader.join(), err_reader.join()) else {
                    return Out::Done {
                        ok: false,
                        stdout: String::new(),
                        stderr: "Could not read Git output as UTF-8".into(),
                    };
                };
                return Out::Done {
                    ok: st.success(),
                    stdout,
                    stderr,
                };
            }
            Ok(None) if start.elapsed() > limit => {
                let _ = child.kill();
                let _ = child.wait();
                return Out::Timeout;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(30)),
            Err(_) => {
                return Out::Done {
                    ok: false,
                    stdout: String::new(),
                    stderr: String::new(),
                }
            }
        }
    }
}

fn ok_text(dir: &Path, args: &[&str]) -> Option<String> {
    match git(dir, args, Duration::from_secs(5)) {
        Out::Done {
            ok: true, stdout, ..
        } => Some(stdout.trim().to_string()),
        _ => None,
    }
}

/// Parses `git rev-list --left-right --count HEAD...@{u}` output into (ahead, behind).
fn parse_counts(s: &str) -> (u32, u32) {
    let mut it = s.split_whitespace().filter_map(|n| n.parse().ok());
    (it.next().unwrap_or(0), it.next().unwrap_or(0))
}

/// Runs `git fetch`, one at a time per repository. Several apps can share a repository, and two
/// fetches at once compete for its refs so that one of them fails.
fn fetch(dir: &Path, limit: Duration) -> Out {
    static LOCKS: Mutex<Option<HashMap<PathBuf, Arc<Mutex<()>>>>> = Mutex::new(None);
    let repo = ok_text(dir, &["rev-parse", "--git-common-dir"])
        .and_then(|common| dir.join(common).canonicalize().ok())
        .unwrap_or_else(|| dir.to_path_buf());
    let lock = LOCKS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_default()
        .entry(repo)
        .or_default()
        .clone();
    let _turn = lock.lock().unwrap_or_else(|e| e.into_inner());
    git(dir, &["fetch", "--quiet"], limit)
}

/// Status of the repository containing `dir`. With `contact`, asks the
/// remote first (at most `fetch_limit`) so the counts are current.
pub fn status(dir: &Path, contact: bool, fetch_limit: Duration) -> GitInfo {
    match git(
        dir,
        &["rev-parse", "--is-inside-work-tree"],
        Duration::from_secs(5),
    ) {
        Out::NotFound => return GitInfo::empty(GitState::Missing),
        Out::Done {
            ok: true,
            ref stdout,
            ..
        } if stdout.trim() == "true" => {}
        _ => return GitInfo::empty(GitState::NotRepo),
    }
    let mut info = GitInfo::empty(GitState::Ok);
    match ok_text(dir, &["symbolic-ref", "--short", "-q", "HEAD"]).filter(|b| !b.is_empty()) {
        Some(b) => info.branch = Some(b),
        None => {
            // Detached HEAD, or a fresh repo with no commits yet.
            info.detached = true;
            info.branch = ok_text(dir, &["rev-parse", "--short", "HEAD"]).filter(|h| !h.is_empty());
        }
    }
    info.dirty = !matches!(changed_files(dir), Ok(files) if files.is_empty());

    if contact {
        info.fetch_failed = !matches!(fetch(dir, fetch_limit), Out::Done { ok: true, .. });
    }
    if !info.detached {
        info.upstream = ok_text(
            dir,
            &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"],
        )
        .filter(|u| !u.is_empty());
        if info.upstream.is_some() {
            if let Some(c) = ok_text(dir, &["rev-list", "--left-right", "--count", "HEAD...@{u}"]) {
                (info.ahead, info.behind) = parse_counts(&c);
            }
        }
    }
    info
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Branches {
    pub current: Option<String>,
    /// Local branch names.
    pub local: Vec<String>,
    /// Remote-only branches (no local branch of that name), e.g. `origin/feature`.
    pub remote: Vec<String>,
}

fn lines(s: &str) -> Vec<String> {
    s.lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

pub fn branches(dir: &Path) -> Branches {
    let local = lines(
        &ok_text(
            dir,
            &["for-each-ref", "--format=%(refname:short)", "refs/heads"],
        )
        .unwrap_or_default(),
    );
    let remote = lines(
        &ok_text(
            dir,
            &["for-each-ref", "--format=%(refname:short)", "refs/remotes"],
        )
        .unwrap_or_default(),
    )
    .into_iter()
    .filter(|r| !r.ends_with("/HEAD") && r.contains('/'))
    .filter(|r| !local.contains(&r.split_once('/').unwrap().1.to_string()))
    .collect();
    let current =
        ok_text(dir, &["symbolic-ref", "--short", "-q", "HEAD"]).filter(|b| !b.is_empty());
    Branches {
        current,
        local,
        remote,
    }
}

/// Tracked files whose content really differs from HEAD (staged or not).
/// Matches what would block a pull or checkout, so it ignores untracked files,
/// submodule state, file-mode bits and CR/LF-only differences (a Windows checkout
/// without autocrlf shows every file as modified in `git status`), and refreshes
/// the index first so stale stat data cannot report phantom changes.
fn changed_files(dir: &Path) -> Result<Vec<String>, String> {
    checked(dir, &["update-index", "-q", "--refresh"])?;
    let args = [
        "-c",
        "core.filemode=false",
        "diff",
        "HEAD",
        "--numstat",
        "-z",
        "--no-renames",
        "--ignore-submodules=all",
        "--ignore-cr-at-eol",
    ];
    match git(dir, &args, Duration::from_secs(20)) {
        Out::Done {
            ok: true, stdout, ..
        } => Ok(parse_numstat_z(&stdout)),
        o => Err(failure(o, "checking local edits")),
    }
}

/// Paths from `git diff --numstat -z --no-renames` output (`added\tdeleted\tpath\0` records).
fn parse_numstat_z(s: &str) -> Vec<String> {
    s.split('\0')
        .filter(|r| !r.is_empty())
        .filter_map(|r| r.splitn(3, '\t').nth(2))
        .map(str::to_string)
        .collect()
}

fn describe_changes(files: &[String]) -> String {
    const MAX: usize = 5;
    let mut shown = files
        .iter()
        .take(MAX)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if files.len() > MAX {
        shown.push_str(&format!(" and {} more", files.len() - MAX));
    }
    shown
}

fn failure(out: Out, what: &str) -> String {
    match out {
        Out::NotFound => "git is not installed".into(),
        Out::Timeout => format!("{what} timed out"),
        Out::Done { stderr, stdout, .. } => {
            let msg = if stderr.trim().is_empty() {
                stdout
            } else {
                stderr
            };
            let msg = msg.trim();
            if msg.is_empty() {
                format!("{what} failed")
            } else {
                msg.to_string()
            }
        }
    }
}

/// Commit sha that `branch` points to on the `origin` remote (one `ls-remote`, no local fetch).
pub fn remote_head(dir: &Path, branch: &str) -> Result<String, String> {
    let r = format!("refs/heads/{branch}");
    match git(dir, &["ls-remote", "origin", &r], Duration::from_secs(20)) {
        Out::Done {
            ok: true, stdout, ..
        } => stdout
            .split_whitespace()
            .next()
            .map(str::to_string)
            .ok_or_else(|| format!("origin has no branch {branch}")),
        o => Err(failure(o, "ls-remote")),
    }
}

/// Switches branch. A remote-only name like `origin/feature` creates a tracking branch.
/// Refuses when there are uncommitted changes to tracked files.
pub fn checkout(dir: &Path, branch: &str) -> Result<(), String> {
    let _guard = MUTATIONS.lock().map_err(|e| e.to_string())?;
    if branch.starts_with('-') {
        return Err("invalid branch name".into());
    }
    let files = changed_files(dir)?;
    if !files.is_empty() {
        return Err(format!(
            "You have uncommitted changes ({}). Commit or stash them before switching branches.",
            describe_changes(&files)
        ));
    }
    let b = branches(dir);
    let out = if b.remote.iter().any(|r| r == branch) {
        let local = branch.split_once('/').map(|x| x.1).unwrap_or(branch);
        git(
            dir,
            &[
                "checkout",
                "--no-overwrite-ignore",
                "--track",
                "-b",
                local,
                branch,
            ],
            Duration::from_secs(60),
        )
    } else if b.local.iter().any(|l| l == branch) {
        git(
            dir,
            &["checkout", "--no-overwrite-ignore", branch],
            Duration::from_secs(60),
        )
    } else {
        return Err(format!("unknown branch {branch}"));
    };
    match out {
        Out::Done { ok: true, .. } => Ok(()),
        o => Err(failure(o, "checkout")),
    }
}

fn names_z(dir: &Path, args: &[&str]) -> Result<Vec<String>, String> {
    match git(dir, args, Duration::from_secs(20)) {
        Out::Done {
            ok: true, stdout, ..
        } => Ok(stdout
            .split('\0')
            .filter(|r| !r.is_empty())
            .map(str::to_string)
            .collect()),
        o => Err(failure(o, "checking repository paths")),
    }
}

/// Whether `path` matches one of the glob patterns (`*` and `?`). A pattern without a `/`
/// is matched against the file name, so `*.gen.ts` covers every folder.
pub fn is_generated(path: &str, patterns: &[String]) -> bool {
    let path = path.replace('\\', "/");
    let name = path.rsplit('/').next().unwrap_or(&path);
    patterns.iter().any(|p| {
        let p = p.trim();
        !p.is_empty()
            && glob(
                p.as_bytes(),
                if p.contains('/') {
                    path.as_bytes()
                } else {
                    name.as_bytes()
                },
            )
    })
}

fn glob(p: &[u8], s: &[u8]) -> bool {
    match p.split_first() {
        None => s.is_empty(),
        Some((b'*', rest)) => (0..=s.len()).any(|i| glob(rest, &s[i..])),
        Some((b'?', rest)) => !s.is_empty() && glob(rest, &s[1..]),
        Some((c, rest)) => s.first() == Some(c) && glob(rest, &s[1..]),
    }
}

/// Pathspec for a name git reported: those are relative to the repository root, while the app
/// folder may be a subfolder of it.
fn top(file: &str) -> String {
    format!(":(top,literal){file}")
}

/// Runs a git command over a set of repository files.
fn git_files(dir: &Path, args: &[&str], files: &[String], what: &str) -> Result<(), String> {
    if files.is_empty() {
        return Ok(());
    }
    let specs: Vec<String> = files.iter().map(|f| top(f)).collect();
    let mut all = args.to_vec();
    all.push("--");
    all.extend(specs.iter().map(String::as_str));
    match git(dir, &all, Duration::from_secs(60)) {
        Out::Done { ok: true, .. } => Ok(()),
        o => Err(failure(o, what)),
    }
}

/// File names from git's "Your local changes to the following files would be overwritten" message.
fn overwritten_files(msg: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut on = false;
    for l in msg.lines() {
        if l.contains("would be overwritten") {
            on = true;
        } else if on && (l.starts_with('\t') || l.starts_with("    ")) {
            out.push(l.trim().to_string());
        } else if on {
            on = false;
        }
    }
    out
}

// Keep a checkout and a pull from racing each other across two app entries.
static MUTATIONS: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn checked(dir: &Path, args: &[&str]) -> Result<String, String> {
    match git(dir, args, Duration::from_secs(60)) {
        Out::Done {
            ok: true, stdout, ..
        } => Ok(stdout.trim().to_owned()),
        o => Err(failure(o, args[0])),
    }
}

fn merge(dir: &Path, tip: &str) -> Result<String, String> {
    checked(
        dir,
        &[
            "merge",
            "--ff-only",
            "--no-autostash",
            "--no-overwrite-ignore",
            tip,
        ],
    )
    .map_err(|msg| {
        let files = overwritten_files(&msg);
        if files.is_empty() {
            msg
        } else {
            format!(
                "Commit, stash or move {} before pulling.\n{msg}",
                describe_changes(&files)
            )
        }
    })
}

/// Only pre-stage updates to existing generated files. Let Git arbitrate every
/// addition and deletion, including collisions with untracked or ignored paths.
pub fn pull_ff(dir: &Path, generated: &[String]) -> Result<String, String> {
    let _guard = MUTATIONS.lock().map_err(|e| e.to_string())?;
    match fetch(dir, Duration::from_secs(60)) {
        Out::Done { ok: true, .. } => {}
        o => return Err(failure(o, "fetch")),
    }
    let tip = checked(dir, &["rev-parse", "--verify", "@{u}^{commit}"])?;
    let head = checked(dir, &["rev-parse", "--verify", "HEAD"])?;
    if head == tip {
        return Ok("Already up to date".into());
    }
    checked(dir, &["merge-base", "--is-ancestor", &head, &tip])
        .map_err(|_| "Cannot fast-forward. Check whether this branch is ahead or diverged.")?;
    let incoming = names_z(
        dir,
        &["diff", "--name-only", "-z", "--no-renames", &head, &tip],
    )?;
    let modified = names_z(
        dir,
        &[
            "diff",
            "--name-only",
            "-z",
            "--no-renames",
            "--diff-filter=M",
            &head,
            &tip,
        ],
    )?;
    let gen: Vec<_> = modified
        .into_iter()
        .filter(|f| is_generated(f, generated))
        .collect();
    let staged = names_z(
        dir,
        &[
            "diff",
            "--cached",
            "--name-only",
            "-z",
            "--no-renames",
            &head,
        ],
    )?;
    let raw = names_z(
        dir,
        &[
            "diff",
            "--name-only",
            "-z",
            "--no-renames",
            "--ignore-submodules=all",
        ],
    )?;
    let real: std::collections::HashSet<_> = changed_files(dir)?.into_iter().collect();
    let incoming: std::collections::HashSet<_> = incoming.into_iter().collect();
    // A staged edit and an opposite work-tree edit can cancel out in diff HEAD.
    // Never infer the index from that comparison.
    if staged
        .iter()
        .any(|f| !gen.contains(f) && incoming.contains(f))
    {
        return Err(format!(
            "Commit or stash staged changes before pulling ({})",
            describe_changes(&staged)
        ));
    }
    let mut cleanup = Vec::new();
    let mut edits = Vec::new();
    for f in raw
        .iter()
        .filter(|f| incoming.contains(*f) && !gen.contains(f))
    {
        if real.contains(f) {
            edits.push(f.clone());
        } else {
            cleanup.push(f.clone());
        }
    }
    if (!edits.is_empty() || !cleanup.is_empty() || !gen.is_empty())
        && staged.iter().any(|f| !gen.contains(f))
    {
        return Err("Commit or stash staged files before automatic reconciliation.".into());
    }
    if checked(dir, &["rev-parse", "HEAD"])? != head {
        return Err("The current commit changed during pull.".into());
    }
    // Keep a recoverable snapshot of both index and working tree before any
    // generated or line-ending replacement. No bare stash pop/drop is safe.
    let backup = if !cleanup.is_empty() || gen.iter().any(|f| staged.contains(f) || raw.contains(f))
    {
        // A file generator can truncate its output while Git is reading it.
        // Only retry this read-only snapshot, before changing the index or tree.
        let mut retries = 3;
        let backup = loop {
            match checked(
                dir,
                &["stash", "create", "AppRunner before generated file cleanup"],
            ) {
                Err(e) if retries > 0 && e.contains("short read while indexing") => {
                    retries -= 1;
                    std::thread::sleep(Duration::from_millis(25));
                }
                result => break result?,
            }
        };
        if !backup.is_empty() {
            checked(
                dir,
                &[
                    "stash",
                    "store",
                    "-m",
                    "AppRunner before generated file cleanup",
                    &backup,
                ],
            )?;
        } else {
            return Err("Could not back up local changes. Pull cancelled.".into());
        }
        Some(backup)
    } else {
        None
    };
    let saved = if edits.is_empty() {
        None
    } else {
        if !staged.is_empty() {
            return Err("Commit staged generated files before merging local edits.".into());
        }
        let label = format!("AppRunner {}", uuid::Uuid::new_v4());
        git_files(
            dir,
            &["stash", "push", "-q", "-m", &label],
            &edits,
            "saving local edits",
        )?;
        let entry = checked(dir, &["log", "-1", "--format=%H %s", "refs/stash"])?;
        if !entry.ends_with(&label) {
            return Err(format!(
                "Could not verify the automatic stash. Check the stash list for {label}."
            ));
        }
        Some(
            entry
                .split_whitespace()
                .next()
                .ok_or("Missing stash ID")?
                .to_owned(),
        )
    };
    let result = (|| {
        git_files(
            dir,
            &["restore", "--worktree"],
            &cleanup,
            "normalizing line endings",
        )?;
        git_files(
            dir,
            &["reset", "-q", &tip],
            &gen,
            "preparing generated files",
        )?;
        let merged = merge(dir, &tip);
        match merged {
            Ok(text) => {
                if gen.is_empty() {
                    return Ok(text);
                }
                // Compare against the pre-merge work tree, not the incoming
                // index. Never replace a file a watcher or user just rewrote.
                let before = backup.as_deref().unwrap_or(&head);
                let changed = names_z(dir, &["diff", "--name-only", "-z", "--no-renames", before])?;
                let stale: Vec<_> = gen
                    .iter()
                    .filter(|f| !changed.contains(f))
                    .cloned()
                    .collect();
                match git_files(
                    dir,
                    &["restore", "--worktree"],
                    &stale,
                    "refreshing generated files",
                ) {
                    Ok(()) => Ok(text),
                    // A generator can also recreate the path between Git's unlink
                    // and create. The merge is committed. Keep the new files and
                    // verify the index before reporting a successful pull.
                    Err(e) if e.lines().all(|l| l.ends_with(": File exists")) => {
                        let root = checked(dir, &["rev-parse", "--show-toplevel"])?;
                        let staged =
                            names_z(dir, &["diff", "--cached", "--name-only", "-z", &tip])?;
                        if checked(dir, &["rev-parse", "HEAD"])? == tip
                            && stale
                                .iter()
                                .all(|f| Path::new(&root).join(f).is_file() && !staged.contains(f))
                        {
                            Ok(format!("{text}\nKept newly regenerated files."))
                        } else {
                            Err(format!("Pulled. Check generated files. {e}"))
                        }
                    }
                    Err(e) => Err(format!("Pulled. Could not refresh generated files. {e}")),
                }
            }
            Err(e) => {
                if checked(dir, &["rev-parse", "HEAD"])? == head {
                    // The second parent of a stash is its original index.
                    let index = backup.as_ref().map(|oid| format!("{oid}^2"));
                    git_files(
                        dir,
                        &["reset", "-q", index.as_ref().unwrap_or(&head)],
                        &gen,
                        "restoring index",
                    )?;
                    if let Some(backup) = &backup {
                        git_files(
                            dir,
                            &["restore", "--source", backup, "--worktree"],
                            &cleanup,
                            "restoring original line endings",
                        )?;
                    }
                }
                Err(e)
            }
        }
    })();
    if let Some(oid) = saved {
        if let Err(e) = checked(dir, &["stash", "apply", "-q", &oid]) {
            return Err(format!(
                "{} Local edits to {} remain in stash {oid}. {e}",
                result.err().unwrap_or_else(|| "Pulled.".into()),
                describe_changes(&edits)
            ));
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(dir: &Path, args: &[&str]) {
        let ok = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?} failed");
    }

    fn commit(dir: &Path, name: &str) {
        std::fs::write(dir.join(name), name).unwrap();
        run(dir, &["add", "."]);
        run(
            dir,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-qm",
                name,
            ],
        );
    }

    #[test]
    fn numstat_paths_parse() {
        assert_eq!(
            parse_numstat_z("1\t2\ta b.txt\0-\t-\tbin\0"),
            vec!["a b.txt", "bin"]
        );
        assert!(parse_numstat_z("").is_empty());
    }

    #[test]
    fn crlf_only_and_untracked_are_not_changes_but_real_edits_are() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        run(d, &["init", "-q", "-b", "main"]);
        run(d, &["config", "core.autocrlf", "false"]);
        commit(d, "one");
        std::fs::write(d.join("new.txt"), "x").unwrap(); // untracked
        std::fs::write(d.join("lines"), "a\nb\n").unwrap();
        run(d, &["add", "lines"]);
        run(
            d,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-qm",
                "lines",
            ],
        );
        std::fs::write(d.join("lines"), "a\r\nb\r\n").unwrap();
        assert!(
            changed_files(d).unwrap().is_empty(),
            "{:?}",
            changed_files(d)
        );
        std::fs::write(d.join("lines"), "a\r\nc\r\n").unwrap();
        assert_eq!(changed_files(d).unwrap(), vec!["lines"]);
    }

    #[test]
    fn apps_in_one_repository_can_check_for_updates_at_the_same_time() {
        let t = tempfile::tempdir().unwrap();
        let (origin, seed, clone) = (
            t.path().join("origin.git"),
            t.path().join("seed"),
            t.path().join("clone"),
        );
        let (o, s) = (origin.to_str().unwrap(), seed.to_str().unwrap());
        run(t.path(), &["init", "-q", "--bare", "-b", "main", o]);
        run(t.path(), &["init", "-q", "-b", "main", s]);
        std::fs::create_dir(seed.join("web")).unwrap();
        commit(&seed, "web/one");
        run(&seed, &["remote", "add", "origin", o]);
        run(&seed, &["push", "-q", "-u", "origin", "main"]);
        run(t.path(), &["clone", "-q", o, clone.to_str().unwrap()]);
        for round in 1..=4 {
            commit(&seed, &format!("round-{round}"));
            run(&seed, &["push", "-q"]);
            std::thread::scope(|scope| {
                let checks: Vec<_> = ["", "web", "", "web"]
                    .iter()
                    .map(|folder| {
                        let dir = clone.join(folder);
                        scope.spawn(move || status(&dir, true, Duration::from_secs(20)))
                    })
                    .collect();
                for check in checks {
                    let info = check.join().unwrap();
                    assert!(!info.fetch_failed, "round {round}");
                    assert_eq!(info.behind, round);
                }
            });
        }
    }

    #[test]
    fn pull_handles_crlf_and_regenerated_files() {
        let t = tempfile::tempdir().unwrap();
        let origin = t.path().join("origin.git");
        let (a, b) = (t.path().join("a"), t.path().join("b"));
        std::fs::create_dir_all(&a).unwrap();
        run(
            t.path(),
            &[
                "init",
                "-q",
                "--bare",
                "-b",
                "main",
                origin.to_str().unwrap(),
            ],
        );
        run(&a, &["init", "-q", "-b", "main"]);
        run(&a, &["config", "core.autocrlf", "false"]);
        std::fs::write(a.join("crlf.txt"), "a\nb\n").unwrap();
        std::fs::write(a.join("routeTree.gen.ts"), "1\n2\n3\n4\n5\n6\n7\n8\n").unwrap();
        std::fs::write(a.join("other.txt"), "o\n").unwrap();
        run(&a, &["add", "."]);
        run(
            &a,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-qm",
                "init",
            ],
        );
        run(&a, &["remote", "add", "origin", origin.to_str().unwrap()]);
        run(&a, &["push", "-q", "-u", "origin", "main"]);
        run(
            t.path(),
            &["clone", "-q", origin.to_str().unwrap(), b.to_str().unwrap()],
        );
        run(&b, &["config", "core.autocrlf", "false"]);

        // Upstream changes both files.
        std::fs::write(a.join("crlf.txt"), "a\nb\nc\n").unwrap();
        std::fs::write(a.join("routeTree.gen.ts"), "1\n2\n3\n4\n5\n6\n7\nEIGHT\n").unwrap();
        run(&a, &["add", "."]);
        run(
            &a,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-qm",
                "up",
            ],
        );
        run(&a, &["push", "-q"]);

        // Local: CRLF-only change on one, real regenerated edit (far from upstream's hunk) on the other.
        std::fs::write(b.join("crlf.txt"), "a\r\nb\r\n").unwrap();
        std::fs::write(b.join("routeTree.gen.ts"), "ONE\n2\n3\n4\n5\n6\n7\n8\n").unwrap();
        pull_ff(&b, &[]).unwrap();
        assert_eq!(
            std::fs::read_to_string(b.join("crlf.txt")).unwrap(),
            "a\nb\nc\n"
        );
        assert_eq!(
            std::fs::read_to_string(b.join("routeTree.gen.ts")).unwrap(),
            "ONE\n2\n3\n4\n5\n6\n7\nEIGHT\n"
        );

        // Conflicting real edit: reported, nothing lost.
        std::fs::write(a.join("other.txt"), "upstream\n").unwrap();
        run(&a, &["add", "."]);
        run(
            &a,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-qm",
                "up2",
            ],
        );
        run(&a, &["push", "-q"]);
        std::fs::write(b.join("other.txt"), "mine\n").unwrap();
        let e = pull_ff(&b, &[]).unwrap_err();
        assert!(e.contains("other.txt") && e.contains("stash"), "{e}");
        let stash = ok_text(&b, &["stash", "list"]).unwrap();
        assert!(!stash.is_empty(), "the edit must be kept in the stash");
    }

    #[test]
    fn generated_files_are_discarded_not_blocking() {
        let t = tempfile::tempdir().unwrap();
        let origin = t.path().join("origin.git");
        let (a, b) = (t.path().join("a"), t.path().join("b"));
        std::fs::create_dir_all(a.join("frontend/src")).unwrap();
        run(
            t.path(),
            &[
                "init",
                "-q",
                "--bare",
                "-b",
                "main",
                origin.to_str().unwrap(),
            ],
        );
        run(&a, &["init", "-q", "-b", "main"]);
        run(&a, &["config", "core.autocrlf", "false"]);
        std::fs::write(a.join("frontend/src/routeTree.gen.ts"), "a\nb\nc\n").unwrap();
        std::fs::write(a.join("src.txt"), "s\n").unwrap();
        run(&a, &["add", "."]);
        run(
            &a,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-qm",
                "init",
            ],
        );
        run(&a, &["remote", "add", "origin", origin.to_str().unwrap()]);
        run(&a, &["push", "-q", "-u", "origin", "main"]);
        run(
            t.path(),
            &["clone", "-q", origin.to_str().unwrap(), b.to_str().unwrap()],
        );
        run(&b, &["config", "core.autocrlf", "false"]);

        // Upstream rewrites the generated file in the same lines the local copy was regenerated.
        std::fs::write(a.join("frontend/src/routeTree.gen.ts"), "a\nUP\nc\n").unwrap();
        std::fs::write(a.join("src.txt"), "upstream\n").unwrap();
        run(&a, &["add", "."]);
        run(
            &a,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-qm",
                "up",
            ],
        );
        run(&a, &["push", "-q"]);

        let pats = vec!["*.gen.ts".to_string()];
        std::fs::write(
            b.join("frontend/src/routeTree.gen.ts"),
            "a\r\nLOCAL\r\nc\r\n",
        )
        .unwrap();
        // Without the pattern the pull is stopped and the message names the file.
        let e = pull_ff(&b, &[]).unwrap_err();
        assert!(e.contains("routeTree.gen.ts") && !e.contains("()"), "{e}");
        run(&b, &["reset", "-q", "--hard", "HEAD~1"]);
        run(&b, &["stash", "clear"]);
        std::fs::write(
            b.join("frontend/src/routeTree.gen.ts"),
            "a\r\nLOCAL\r\nc\r\n",
        )
        .unwrap();
        // Real local edit to a source file that the pull also changes is not discarded.
        pull_ff(&b, &pats).unwrap();
        assert_eq!(
            std::fs::read_to_string(b.join("frontend/src/routeTree.gen.ts")).unwrap(),
            "a\nUP\nc\n"
        );
        assert_eq!(
            std::fs::read_to_string(b.join("src.txt")).unwrap(),
            "upstream\n"
        );
    }

    #[test]
    fn generated_files_discarded_when_app_is_a_repo_subfolder() {
        let t = tempfile::tempdir().unwrap();
        let origin = t.path().join("origin.git");
        let (a, b) = (t.path().join("a"), t.path().join("b"));
        std::fs::create_dir_all(a.join("frontend/src")).unwrap();
        std::fs::create_dir_all(a.join("backend")).unwrap();
        run(
            t.path(),
            &[
                "init",
                "-q",
                "--bare",
                "-b",
                "main",
                origin.to_str().unwrap(),
            ],
        );
        run(&a, &["init", "-q", "-b", "main"]);
        run(&a, &["config", "core.autocrlf", "false"]);
        std::fs::write(a.join("frontend/src/routeTree.gen.ts"), "a\nb\nc\n").unwrap();
        std::fs::write(a.join("backend/x.txt"), "x\n").unwrap();
        run(&a, &["add", "."]);
        run(
            &a,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-qm",
                "init",
            ],
        );
        run(&a, &["remote", "add", "origin", origin.to_str().unwrap()]);
        run(&a, &["push", "-q", "-u", "origin", "main"]);
        run(
            t.path(),
            &["clone", "-q", origin.to_str().unwrap(), b.to_str().unwrap()],
        );
        run(&b, &["config", "core.autocrlf", "false"]);
        std::fs::write(a.join("frontend/src/routeTree.gen.ts"), "a\nUP\nc\n").unwrap();
        run(&a, &["add", "."]);
        run(
            &a,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-qm",
                "up",
            ],
        );
        run(&a, &["push", "-q"]);
        std::fs::write(b.join("frontend/src/routeTree.gen.ts"), "a\r\nUP2\r\nc\r\n").unwrap();
        let pats = vec!["routeTree.gen.ts".to_string()];
        // The app folder is the repo's frontend/ subfolder; also staged local edit.
        run(&b, &["add", "frontend/src/routeTree.gen.ts"]);
        pull_ff(&b.join("frontend"), &pats).unwrap();
        assert_eq!(
            std::fs::read_to_string(b.join("frontend/src/routeTree.gen.ts")).unwrap(),
            "a\nUP\nc\n"
        );
    }

    /// A running dev server rewrites its generated file the moment git restores it, so the file
    /// is never clean when the merge looks. The pull must succeed anyway.
    #[test]
    fn pull_succeeds_while_a_dev_server_keeps_rewriting_the_generated_file() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;

        let t = tempfile::tempdir().unwrap();
        let origin = t.path().join("origin.git");
        let (a, b) = (t.path().join("a"), t.path().join("b"));
        std::fs::create_dir_all(a.join("frontend/src")).unwrap();
        run(
            t.path(),
            &[
                "init",
                "-q",
                "--bare",
                "-b",
                "main",
                origin.to_str().unwrap(),
            ],
        );
        run(&a, &["init", "-q", "-b", "main"]);
        run(&a, &["config", "core.autocrlf", "false"]);
        std::fs::write(a.join("frontend/src/routeTree.gen.ts"), "a\nb\nc\n").unwrap();
        std::fs::write(a.join("src.txt"), "s\n").unwrap();
        run(&a, &["add", "."]);
        run(
            &a,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-qm",
                "init",
            ],
        );
        run(&a, &["remote", "add", "origin", origin.to_str().unwrap()]);
        run(&a, &["push", "-q", "-u", "origin", "main"]);
        run(
            t.path(),
            &[
                "clone",
                "-q",
                "-c",
                "core.autocrlf=true",
                origin.to_str().unwrap(),
                b.to_str().unwrap(),
            ],
        );
        std::fs::write(a.join("frontend/src/routeTree.gen.ts"), "a\nUP\nc\n").unwrap();
        std::fs::write(a.join("src.txt"), "upstream\n").unwrap();
        run(&a, &["add", "."]);
        run(
            &a,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-qm",
                "up",
            ],
        );
        run(&a, &["push", "-q"]);

        let file = b.join("frontend/src/routeTree.gen.ts");
        std::fs::write(&file, "local\n").unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let watcher = {
            let (stop, file) = (stop.clone(), file.clone());
            std::thread::spawn(move || {
                let mut n = 0usize;
                while !stop.load(Ordering::Relaxed) {
                    n += 1;
                    let _ = std::fs::write(&file, format!("regenerated{}\n", "x".repeat(n % 7)));
                    std::thread::sleep(Duration::from_millis(1));
                }
            })
        };
        let result = pull_ff(&b, &["*.gen.ts".to_string()]);
        stop.store(true, Ordering::Relaxed);
        watcher.join().unwrap();

        result.unwrap();
        assert_eq!(
            ok_text(&b, &["rev-parse", "HEAD"]),
            ok_text(&a, &["rev-parse", "HEAD"])
        );
        assert_eq!(
            std::fs::read_to_string(b.join("src.txt")).unwrap().trim(),
            "upstream"
        );
        assert_eq!(
            ok_text(&b, &["diff", "--cached", "--name-only"]).unwrap(),
            ""
        );
    }

    #[test]
    fn glob_matching() {
        let p = vec!["*.gen.ts".to_string(), "docs/out/*".to_string()];
        assert!(is_generated("frontend/src/routeTree.gen.ts", &p));
        assert!(is_generated("docs/out/a.txt", &p));
        assert!(!is_generated("src/route.ts", &p));
    }

    #[test]
    fn overwritten_names_parse() {
        let m = "error: Your local changes to the following files would be overwritten by merge:\n\ta/b.ts\n\tc.ts\nPlease commit";
        assert_eq!(overwritten_files(m), vec!["a/b.ts", "c.ts"]);
    }

    #[test]
    fn counts_parse() {
        assert_eq!(parse_counts("2\t5\n"), (2, 5));
        assert_eq!(parse_counts(""), (0, 0));
    }

    #[test]
    fn not_a_repo() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(
            status(d.path(), false, Duration::from_secs(5)).state,
            GitState::NotRepo
        );
    }

    #[test]
    fn tracks_upstream_ahead_behind_and_detached() {
        let t = tempfile::tempdir().unwrap();
        let origin = t.path().join("origin.git");
        let a = t.path().join("a");
        let b = t.path().join("b");
        std::fs::create_dir_all(&a).unwrap();
        run(
            t.path(),
            &[
                "init",
                "-q",
                "--bare",
                "-b",
                "main",
                origin.to_str().unwrap(),
            ],
        );
        run(&a, &["init", "-q", "-b", "main"]);
        commit(&a, "one");
        run(&a, &["remote", "add", "origin", origin.to_str().unwrap()]);
        run(&a, &["push", "-q", "-u", "origin", "main"]);
        run(
            t.path(),
            &["clone", "-q", origin.to_str().unwrap(), b.to_str().unwrap()],
        );

        let lim = Duration::from_secs(20);
        let i = status(&b, true, lim);
        assert_eq!(
            (
                i.branch.as_deref(),
                i.upstream.as_deref(),
                i.ahead,
                i.behind
            ),
            (Some("main"), Some("origin/main"), 0, 0)
        );

        commit(&a, "two");
        run(&a, &["push", "-q"]);
        assert_eq!(status(&b, false, lim).behind, 0, "no fetch, no news");
        let i = status(&b, true, lim);
        assert_eq!((i.ahead, i.behind, i.fetch_failed), (0, 1, false));

        commit(&b, "local");
        let i = status(&b, false, lim);
        assert_eq!((i.ahead, i.behind), (1, 1));

        // Fast-forward refuses a diverged branch, then works once ahead is gone.
        assert!(pull_ff(&b, &[]).is_err());
        run(&b, &["reset", "-q", "--hard", "origin/main"]);
        assert!(pull_ff(&b, &[]).is_ok());
        assert_eq!(
            remote_head(&b, "main").unwrap(),
            ok_text(&a, &["rev-parse", "HEAD"]).unwrap()
        );
        assert!(remote_head(&b, "nope").is_err());

        // Branch listing and switching, incl. creating a tracking branch.
        run(&a, &["checkout", "-q", "-b", "feat"]);
        commit(&a, "feat");
        run(&a, &["push", "-q", "-u", "origin", "feat"]);
        status(&b, true, lim);
        let br = branches(&b);
        assert_eq!(br.current.as_deref(), Some("main"));
        assert_eq!(br.remote, vec!["origin/feat".to_string()]);
        checkout(&b, "origin/feat").unwrap();
        assert_eq!(branches(&b).current.as_deref(), Some("feat"));
        checkout(&b, "main").unwrap();
        std::fs::write(b.join("one"), "changed").unwrap();
        assert!(checkout(&b, "feat").unwrap_err().contains("uncommitted"));
        assert!(checkout(&b, "--evil").is_err());
        run(&b, &["checkout", "-q", "--", "one"]);
        commit(&b, "local");

        run(&b, &["checkout", "-q", "--detach"]);
        let i = status(&b, false, lim);
        assert!(i.detached && i.upstream.is_none());

        run(&b, &["checkout", "-q", "-b", "local-only"]);
        let i = status(&b, false, lim);
        assert!(i.upstream.is_none() && !i.detached);
    }
}
