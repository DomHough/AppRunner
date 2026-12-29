#![cfg(unix)]

use runner_core::{
    git,
    host::{self, HostOptions, RemoteManager},
    launch::LaunchSpec,
    model, portmap, ports,
    process::{Manager, RunState, Runner, Sink, StateEvent},
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Barrier},
    thread::{self, sleep},
    time::{Duration, Instant},
};
use tempfile::{tempdir, TempDir};

fn git_cmd(dir: &Path, args: &[&str]) -> String {
    let result = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap()
}

// The only remote is a second local repository inside this fixture.
fn projects() -> (TempDir, PathBuf, PathBuf) {
    let tmp = tempdir().unwrap();
    let upstream = tmp.path().join("upstream");
    let local = tmp.path().join("local");
    git_cmd(tmp.path(), &["init", "-q", "-b", "main", "upstream"]);
    fs::write(upstream.join("source.txt"), "first\nbase\nthird\n").unwrap();
    fs::write(upstream.join("old.gen.ts"), "tracked\n").unwrap();
    commit(&upstream);
    git_cmd(tmp.path(), &["clone", "-q", "upstream", "local"]);
    git_cmd(&local, &["config", "core.autocrlf", "false"]);
    (tmp, upstream, local)
}

fn commit(dir: &Path) {
    git_cmd(dir, &["add", "-A"]);
    git_cmd(
        dir,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.org",
            "commit",
            "-qm",
            "fixture",
        ],
    );
}

#[test]
fn preserve_staged_edit_when_worktree_differs_from_head_only_by_crlf() {
    let (_tmp, upstream, local) = projects();
    fs::write(upstream.join("source.txt"), "first\nupstream\nthird\n").unwrap();
    commit(&upstream);
    fs::write(local.join("source.txt"), "first\nwork I staged\nthird\n").unwrap();
    git_cmd(&local, &["add", "source.txt"]);
    fs::write(local.join("source.txt"), "first\r\nbase\r\nthird\r\n").unwrap();
    let result = git::pull_ff(&local, &model::default_generated());
    let staged = git_cmd(&local, &["show", ":source.txt"]);
    let stashes = git_cmd(&local, &["stash", "list"]);
    assert!(
        staged.contains("work I staged"),
        "staged edit missing, pull={result:?}, index={staged:?}, stashes={stashes:?}"
    );
}

#[test]
fn protect_untracked_file_even_when_its_name_matches_a_generated_pattern() {
    let (_tmp, upstream, local) = projects();
    fs::write(upstream.join("new.gen.ts"), "upstream").unwrap();
    commit(&upstream);
    fs::write(local.join("new.gen.ts"), "untracked local work").unwrap();
    let result = git::pull_ff(&local, &model::default_generated());
    assert_eq!(
        fs::read_to_string(local.join("new.gen.ts")).unwrap(),
        "untracked local work",
        "pull={result:?}"
    );
}

#[test]
fn deletion_of_clean_generated_file_should_fast_forward() {
    let (_tmp, upstream, local) = projects();
    fs::remove_file(upstream.join("old.gen.ts")).unwrap();
    commit(&upstream);
    let result = git::pull_ff(&local, &model::default_generated());
    assert!(
        result.is_ok() && !local.join("old.gen.ts").exists(),
        "pull={result:?}"
    );
}

struct Silent;
impl Sink for Silent {
    fn output(&self, _: &str, _: &str) {}
    fn state(&self, _: &StateEvent) {}
}

fn manager() -> Manager {
    Manager::new(Arc::new(Silent)).with_grace(Duration::from_millis(500))
}

fn spec(dir: &Path, id: &str, script: &str, ready: Option<&str>) -> LaunchSpec {
    LaunchSpec {
        id: id.into(),
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script.into()],
        cwd: dir.to_string_lossy().into_owned(),
        env: Default::default(),
        ready_pattern: ready.map(String::from),
        url_pattern: None,
        url_template: None,
        display: id.into(),
    }
}

fn wait_for(f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(8),
            "fixture timed out"
        );
        sleep(Duration::from_millis(15));
    }
}

#[test]
fn stopping_a_group_cancels_the_waiting_launch() {
    let tmp = tempdir().unwrap();
    let m = manager();
    m.start_many(
        vec![
            spec(tmp.path(), "a", "echo booting; sleep 5", Some("ready")),
            spec(tmp.path(), "b", "echo started > second", None),
        ],
        true,
    );
    wait_for(|| m.buffer("a").contains("booting"));
    // Same order as stop_group and stop_app.
    m.stop("b");
    m.stop("a");
    wait_for(|| !m.is_active("a"));
    sleep(Duration::from_millis(650));
    m.stop_all();
    assert!(!tmp.path().join("second").exists(), "B started after Stop");
}

#[test]
fn simultaneous_start_requests_should_spawn_exactly_once() {
    let tmp = tempdir().unwrap();
    let m = manager();
    let barrier = Arc::new(Barrier::new(2));
    let workers: Vec<_> = (0..2)
        .map(|_| {
            let m = m.clone();
            let barrier = barrier.clone();
            let launch = spec(tmp.path(), "same", "echo $$ >> starts; sleep 1", None);
            thread::spawn(move || {
                barrier.wait();
                m.start(&launch).is_ok()
            })
        })
        .collect();
    let accepted: Vec<_> = workers.into_iter().map(|h| h.join().unwrap()).collect();
    sleep(Duration::from_millis(1150));
    m.stop_all();
    let starts = fs::read_to_string(tmp.path().join("starts")).unwrap();
    assert_eq!(
        starts.lines().count(),
        1,
        "accepted={accepted:?}, child PIDs={starts:?}"
    );
}

#[test]
fn stop_should_end_the_process_group_even_if_the_leader_exits_first() {
    let tmp = tempdir().unwrap();
    let m = manager();
    let launch = spec(
        tmp.path(),
        "parent",
        "(trap '' HUP INT; echo child-up; sleep 2; echo survived > late) & wait",
        Some("child-up"),
    );
    m.start(&launch).unwrap();
    wait_for(|| {
        m.state("parent")
            .is_some_and(|s| s.state == RunState::Running)
    });
    m.stop("parent");
    wait_for(|| !m.is_active("parent"));
    sleep(Duration::from_millis(2150));
    assert!(
        !tmp.path().join("late").exists(),
        "child kept working after stop"
    );
}

#[test]
fn reattaching_to_a_command_without_a_ready_regex_shows_only_the_latest_run() {
    let tmp = tempdir().unwrap();
    let opts = HostOptions {
        dir: tmp.path().into(),
        sha: "review".into(),
        idle_exit: Duration::from_secs(5),
    };
    let host_thread = thread::spawn(move || host::run_host(opts).unwrap());
    wait_for(|| host::read_file(tmp.path()).is_some());
    let attach = || {
        RemoteManager::attach(
            tmp.path().into(),
            tmp.path().join("unused"),
            "review".into(),
            Arc::new(Silent),
        )
        .unwrap()
    };
    let a = attach();
    for script in ["echo FIRST", "echo SECOND"] {
        a.start(&spec(tmp.path(), "test", script, None)).unwrap();
        wait_for(|| {
            a.state("test")
                .is_some_and(|s| s.state == RunState::Stopped)
        });
    }
    let b = attach();
    let history = b.buffer("test");
    a.shutdown().unwrap();
    host_thread.join().unwrap();
    assert!(
        history.contains("SECOND") && !history.contains("FIRST"),
        "history={history:?}"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn port_overview_detects_a_busy_loopback_port() {
    let socket = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = socket.local_addr().unwrap().port();
    assert!(!ports::is_free(port));
    let input = portmap::Input {
        id: "x".into(),
        app: "x".into(),
        name: "x".into(),
        kind: portmap::Kind::App,
        port: Some(port),
        source: None,
        running: false,
        pid: None,
    };
    let rows = portmap::analyze(vec![input], &portmap::listeners(), &portmap::processes());
    assert!(
        rows[0]
            .conflicts
            .iter()
            .any(|c| matches!(c, portmap::Conflict::InUse { .. })),
        "{rows:?}"
    );
}

/// Each child has its own PATH. Other tests and real repositories are unaffected.
#[test]
fn git_failures_preserve_local_work() {
    use std::os::unix::fs::PermissionsExt;
    if let Some(path) = std::env::var_os("RUNNER_FAILURE_REPO") {
        let error = git::pull_ff(Path::new(&path), &model::default_generated()).unwrap_err();
        assert!(error.contains("fixture failure"), "{error}");
        return;
    }
    let real_git = Command::new("/bin/sh")
        .args(["-c", "command -v git"])
        .output()
        .unwrap();
    let git_path = String::from_utf8(real_git.stdout).unwrap();
    for phase in ["--numstat", "stash", "merge", "merge-generated"] {
        let (tmp, upstream, local) = projects();
        git_cmd(&local, &["config", "user.name", "Fixture"]);
        git_cmd(&local, &["config", "user.email", "fixture@example.org"]);
        fs::write(upstream.join("source.txt"), "first\nbase\nupstream\n").unwrap();
        commit(&upstream);
        let work = "my local work\nbase\nthird\n";
        fs::write(local.join("source.txt"), work).unwrap();
        if phase == "merge-generated" {
            git_cmd(&local, &["restore", "--worktree", "source.txt"]);
            fs::write(upstream.join("old.gen.ts"), "upstream generated\n").unwrap();
            commit(&upstream);
            fs::write(local.join("old.gen.ts"), "my staged contents\n").unwrap();
            git_cmd(&local, &["add", "old.gen.ts"]);
            fs::write(local.join("old.gen.ts"), "my unstaged contents\n").unwrap();
        }
        let wrapper = tmp.path().join("git");
        fs::write(
            &wrapper,
            r#"#!/bin/sh
for arg; do
    if [ "$arg" = "$FAIL_PHASE" ]; then echo "fixture failure" >&2; exit 1; fi
done
exec "$REAL_GIT" "$@"
"#,
        )
        .unwrap();
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).unwrap();
        let path = std::env::join_paths(
            std::iter::once(tmp.path().to_owned())
                .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "git_failures_preserve_local_work"])
            .env("PATH", path)
            .env("RUNNER_FAILURE_REPO", &local)
            .env("REAL_GIT", git_path.trim())
            .env(
                "FAIL_PHASE",
                if phase == "merge-generated" {
                    "merge"
                } else {
                    phase
                },
            )
            .status()
            .unwrap();
        assert!(status.success(), "{phase}");
        if phase == "merge-generated" {
            assert_eq!(
                fs::read_to_string(local.join("old.gen.ts")).unwrap(),
                "my unstaged contents\n"
            );
            assert_eq!(
                git_cmd(&local, &["show", ":old.gen.ts"]),
                "my staged contents\n"
            );
            continue;
        }

        assert_eq!(
            fs::read_to_string(local.join("source.txt")).unwrap(),
            work,
            "{phase}"
        );
        assert_eq!(
            git_cmd(&local, &["show", ":source.txt"]),
            "first\nbase\nthird\n"
        );
    }
}

#[test]
fn ordered_launch_aborts_on_crash_and_reports_failure() {
    struct Report(std::sync::mpsc::Sender<String>);
    impl Sink for Report {
        fn output(&self, _: &str, _: &str) {}
        fn state(&self, _: &StateEvent) {}
        fn error(&self, message: &str) {
            self.0.send(message.to_string()).unwrap();
        }
    }
    let tmp = tempdir().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let m = Manager::new(Arc::new(Report(tx)));
    let next = spec(tmp.path(), "next", "touch unexpected", None);
    let fail = spec(tmp.path(), "first", "exit 1", Some("ready"));
    m.schedule(vec![fail, next.clone()], true).unwrap();
    assert!(rx
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .contains("readiness"));
    m.shutdown().unwrap();
    assert!(m.start(&next).is_err());
    assert!(m.schedule(vec![next], true).is_err());
    assert!(!tmp.path().join("unexpected").exists());
}

#[test]
fn log_replay_is_bounded_and_removed_histories_stay_removed() {
    let tmp = tempdir().unwrap();
    let m = manager();
    let script = "echo begin; while [ ! -f go ]; do sleep 0.03; done; awk 'BEGIN {for(i=0;i<90000;i++) print i, \"example log line\"}'; echo last";
    m.start(&spec(tmp.path(), "log", script, None)).unwrap();
    wait_for(|| m.buffer("log").contains("begin"));
    let initial = m.read_log("log", "").unwrap();
    assert!(initial.reset);
    fs::write(tmp.path().join("go"), "").unwrap();
    wait_for(|| !m.is_active("log"));
    let page = m.read_log("log", &initial.cursor).unwrap();
    assert!(page.reset);
    assert!(page.data.len() <= 512 * 1024 && page.data.contains("last"));
    let delta = m.read_log("log", &page.cursor).unwrap();
    assert!(!delta.reset && delta.data.is_empty());
    m.clear_log("log").unwrap();
    let cleared = m.read_log("log", &page.cursor).unwrap();
    assert!(cleared.reset && cleared.data.is_empty());
    m.start(&spec(tmp.path(), "log", "echo run-two", None))
        .unwrap();
    wait_for(|| !m.is_active("log"));
    let fresh = m.read_log("log", &page.cursor).unwrap();
    assert!(fresh.reset && fresh.data.contains("run-two") && !fresh.data.contains("last"));
    m.forget("log").unwrap();
    assert!(m.state("log").is_none() && m.buffer("log").is_empty());
}

#[test]
fn private_config_and_stale_host_identity() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempdir().unwrap();
    runner_core::config::save(tmp.path(), &model::Config::default()).unwrap();
    let mode = fs::metadata(tmp.path().join("apps.json"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o077, 0);
    let expected = host::HostFile {
        port: 0,
        token: "old".into(),
        pid: 1,
        protocol: 1,
        sha: "old".into(),
    };
    let replacement = host::HostFile {
        token: "new".into(),
        ..expected.clone()
    };
    fs::write(
        tmp.path().join("host.json"),
        serde_json::to_vec(&replacement).unwrap(),
    )
    .unwrap();
    assert!(host::retire_legacy(tmp.path(), &expected)
        .unwrap_err()
        .to_string()
        .contains("changed"));
}
