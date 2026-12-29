#![cfg(windows)]

use runner_core::launch::LaunchSpec;
use runner_core::process::{Manager, Sink, StateEvent};
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};

struct Silent;
impl Sink for Silent {
    fn output(&self, _: &str, _: &str) {}
    fn state(&self, _: &StateEvent) {}
}

fn fixture(dir: &std::path::Path, id: &str, command: &str) -> LaunchSpec {
    LaunchSpec {
        id: id.to_string(),
        program: "powershell.exe".into(),
        args: vec![
            "-NoProfile".into(),
            "-NonInteractive".into(),
            "-Command".into(),
            command.into(),
        ],
        cwd: dir.display().to_string(),
        env: Default::default(),
        ready_pattern: Some("never-ready".into()),
        url_pattern: None,
        url_template: None,
        display: id.into(),
    }
}

#[test]
fn one_windows_launch_wins_and_stop_cancels_the_rest() {
    let tmp = tempfile::tempdir().unwrap();
    let m = Manager::new(Arc::new(Silent)).with_grace(Duration::from_millis(300));
    let first = fixture(
        tmp.path(),
        "first",
        "Write-Output booting; Start-Sleep -Seconds 30",
    );
    let second = fixture(tmp.path(), "second", "New-Item unexpected -ItemType File");
    let barrier = Arc::new(Barrier::new(2));
    let contenders: Vec<_> = (0..2)
        .map(|_| {
            let manager = m.clone();
            let gate = barrier.clone();
            let batch = vec![first.clone(), second.clone()];
            std::thread::spawn(move || {
                gate.wait();
                manager.schedule(batch, true).is_ok()
            })
        })
        .collect();
    let accepted = contenders
        .into_iter()
        .map(|worker| worker.join().unwrap())
        .filter(|ok| *ok)
        .count();
    assert_eq!(accepted, 1);
    let end = Instant::now() + Duration::from_secs(15);
    while !m.buffer("first").contains("booting") && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(50));
    }
    let started = m.buffer("first").contains("booting");
    m.stop("second");
    m.shutdown().unwrap();
    assert!(started);
    assert!(!m.is_active("first"));
    assert!(m.state("second").is_none());
    assert!(!tmp.path().join("unexpected").exists());
}
