//! Process management: one pseudo-terminal per running app, output streaming,
//! ready/URL detection, graceful stop with forced process-tree kill.

use crate::job::Job;
use crate::launch::LaunchSpec;
use anyhow::{anyhow, Result};
use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Terminal width given to launched apps. Wide on purpose: the log view wraps
/// (or scrolls) lines itself, so the pty must not break them first.
const LOG_COLS: u16 = 1000;
const BUFFER_CAP: usize = 512 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LogPage {
    pub cursor: String,
    pub reset: bool,
    pub data: String,
}

struct History {
    epoch: uuid::Uuid,
    next: u64,
    text: String,
}

impl Default for History {
    fn default() -> Self {
        Self {
            epoch: uuid::Uuid::new_v4(),
            next: 0,
            text: String::new(),
        }
    }
}

impl History {
    fn append(&mut self, text: &str) {
        self.next += text.len() as u64;
        push_capped(&mut self.text, text);
    }
    fn page(&self, cursor: &str) -> LogPage {
        let first = self.next - self.text.len() as u64;
        let offset = cursor.split_once(':').and_then(|(epoch, offset)| {
            if uuid::Uuid::parse_str(epoch).ok()? != self.epoch {
                return None;
            }
            let n = offset.parse::<u64>().ok()?.checked_sub(first)?;
            self.text.get(n as usize..)
        });
        LogPage {
            cursor: format!("{}:{}", self.epoch, self.next),
            reset: offset.is_none(),
            data: offset.unwrap_or(&self.text).to_owned(),
        }
    }
}

type Batch = Arc<AtomicBool>;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunState {
    Stopped,
    Starting,
    Running,
    Stopping,
    Crashed,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StateEvent {
    pub id: String,
    pub state: RunState,
    pub url: Option<String>,
    pub exit_code: Option<i32>,
    pub pid: Option<u32>,
}

/// Receives console output and state changes (implemented by the UI layer).
pub trait Sink: Send + Sync {
    fn output(&self, id: &str, data: &str);
    fn state(&self, ev: &StateEvent);
    fn error(&self, _message: &str) {}
}

struct Run {
    gen: u64,
    state: RunState,
    url: Option<String>,
    pid: Option<u32>,
    writer: Box<dyn Write + Send>,
    /// Held so the pseudo-terminal stays open while the app runs.
    _master: Box<dyn MasterPty + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    /// Windows job holding the whole process tree; dropping it kills any leftovers.
    job: Option<Job>,
}

#[derive(Default)]
struct Inner {
    runs: HashMap<String, Run>,
    buffers: HashMap<String, History>,
    last: HashMap<String, StateEvent>,
    next_gen: u64,
    #[cfg(unix)]
    cleanup_failed: HashMap<String, u32>,
}

#[derive(Clone)]
pub struct Manager {
    inner: Arc<Mutex<Inner>>,
    sink: Arc<dyn Sink>,
    grace: Duration,
    // Serialize admission, cancellation and publication, never the PTY read loop.
    operations: Arc<Mutex<HashMap<String, Batch>>>,
    closing: Arc<AtomicBool>,
}

fn ansi_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b\][^\x07]*\x07").unwrap())
}

/// Appends console text, dropping the oldest whole lines once the buffer exceeds its cap.
pub fn push_capped(buf: &mut String, text: &str) {
    // Trim before appending to avoid doubling a full allocation. Do not
    // discard a whole long line if its only newline is near the end.
    let mut text = text;
    if text.len() >= BUFFER_CAP {
        buf.clear();
        let mut start = text.len() - BUFFER_CAP;
        while !text.is_char_boundary(start) {
            start += 1;
        }
        text = &text[start..];
    }
    let needed = buf.len() + text.len();
    if needed > BUFFER_CAP {
        let mut cut = (needed - BUFFER_CAP * 3 / 4).min(buf.len());
        while !buf.is_char_boundary(cut) {
            cut += 1;
        }
        if let Some(nl) = buf[cut..].find('\n').filter(|&n| n < 8192) {
            cut += nl + 1;
        }
        buf.drain(..cut);
    }
    if buf.len() + text.len() > buf.capacity() && buf.capacity() >= BUFFER_CAP / 2 {
        buf.reserve_exact(BUFFER_CAP - buf.len());
    }
    buf.push_str(text);
}

/// What the launcher needs from a process manager: the in-process [`Manager`], or a client of the
/// background host (`host` module) that keeps apps alive across launcher restarts.
pub trait Runner: Send + Sync {
    fn state(&self, id: &str) -> Option<StateEvent>;
    fn all_states(&self) -> Vec<StateEvent>;
    fn read_log(&self, id: &str, cursor: &str) -> Result<LogPage>;
    fn clear_log(&self, id: &str) -> Result<()>;
    fn forget(&self, id: &str) -> Result<()>;
    fn is_active(&self, id: &str) -> bool;
    fn start(&self, spec: &LaunchSpec) -> Result<()>;
    fn stop(&self, id: &str) -> Result<()>;
    fn restart(&self, spec: &LaunchSpec) -> Result<()>;
    fn stop_all(&self) -> Result<()>;
    fn shutdown(&self) -> Result<()>;
    fn start_many(&self, specs: Vec<LaunchSpec>, wait_for_ready: bool) -> Result<()>;
    /// Root process id of a running launch, when this runner knows it.
    fn pid(&self, _id: &str) -> Option<u32> {
        None
    }
}

impl Runner for Manager {
    fn state(&self, id: &str) -> Option<StateEvent> {
        Manager::state(self, id)
    }
    fn all_states(&self) -> Vec<StateEvent> {
        Manager::all_states(self)
    }
    fn read_log(&self, id: &str, cursor: &str) -> Result<LogPage> {
        Ok(self
            .inner
            .lock()
            .unwrap()
            .buffers
            .get(id)
            .map(|h| h.page(cursor))
            .unwrap_or_else(|| LogPage {
                cursor: String::new(),
                reset: !cursor.is_empty(),
                data: String::new(),
            }))
    }
    fn clear_log(&self, id: &str) -> Result<()> {
        self.inner.lock().unwrap().buffers.remove(id);
        Ok(())
    }
    fn forget(&self, id: &str) -> Result<()> {
        self.stop(id);
        if !self.wait_stopped(id, self.grace + Duration::from_secs(5)) {
            return Err(anyhow!("Timed out stopping {id}"));
        }
        let mut ops = self.operations.lock().unwrap();
        Self::cancel(&mut ops, id);
        self.check_cleanup(id)?;
        let mut g = self.inner.lock().unwrap();
        if g.runs.contains_key(id) {
            return Err(anyhow!("Configuration restarted during removal"));
        }
        g.buffers.remove(id);
        g.last.remove(id);
        Ok(())
    }
    fn is_active(&self, id: &str) -> bool {
        Manager::is_active(self, id)
    }
    fn start(&self, spec: &LaunchSpec) -> Result<()> {
        Manager::start(self, spec)
    }
    fn stop(&self, id: &str) -> Result<()> {
        Manager::stop(self, id);
        Ok(())
    }
    fn restart(&self, spec: &LaunchSpec) -> Result<()> {
        Manager::restart(self, spec)
    }
    fn shutdown(&self) -> Result<()> {
        Manager::shutdown(self)
    }
    fn stop_all(&self) -> Result<()> {
        self.stop_everything()
    }
    fn start_many(&self, specs: Vec<LaunchSpec>, wait_for_ready: bool) -> Result<()> {
        self.schedule(specs, wait_for_ready)
    }
    fn pid(&self, id: &str) -> Option<u32> {
        self.inner.lock().unwrap().runs.get(id).and_then(|r| r.pid)
    }
}

pub fn strip_ansi(s: &str) -> String {
    ansi_re().replace_all(s, "").into_owned()
}

#[cfg(unix)]
fn group_exists(pid: u32) -> bool {
    (unsafe { libc::killpg(pid as i32, 0) == 0 })
        || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

pub fn kill_tree(pid: u32) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .status();
    }
    #[cfg(not(windows))]
    {
        // The pty child is a session leader, so its pid is the process group id.
        if pid > 1 && pid <= i32::MAX as u32 {
            // SAFETY: a positive PGID targets only the PTY session's group.
            unsafe {
                libc::killpg(pid as i32, libc::SIGKILL);
            }
        }
    }
}

impl Manager {
    pub fn new(sink: Arc<dyn Sink>) -> Self {
        Self {
            inner: Arc::default(),
            closing: Arc::default(),
            operations: Arc::default(),
            sink,
            grace: Duration::from_secs(5),
        }
    }

    /// How long a graceful stop (Ctrl+C) may take before the tree is killed.
    pub fn with_grace(mut self, grace: Duration) -> Self {
        self.grace = grace;
        self
    }

    pub fn state(&self, id: &str) -> Option<StateEvent> {
        self.inner.lock().unwrap().last.get(id).cloned()
    }

    pub fn all_states(&self) -> Vec<StateEvent> {
        self.inner.lock().unwrap().last.values().cloned().collect()
    }

    pub fn buffer(&self, id: &str) -> String {
        self.inner
            .lock()
            .unwrap()
            .buffers
            .get(id)
            .map(|h| h.text.clone())
            .unwrap_or_default()
    }

    pub fn is_active(&self, id: &str) -> bool {
        self.inner.lock().unwrap().runs.contains_key(id)
    }

    fn emit_state(&self, ev: StateEvent) {
        self.inner
            .lock()
            .unwrap()
            .last
            .insert(ev.id.clone(), ev.clone());
        self.sink.state(&ev);
    }

    fn emit_output(&self, id: &str, gen: u64, text: &str) {
        {
            let mut g = self.inner.lock().unwrap();
            if g.runs.get(id).is_none_or(|r| r.gen != gen) {
                return;
            }
            if let Some(history) = g.buffers.get_mut(id) {
                history.append(text);
            } else {
                g.buffers.entry(id.to_owned()).or_default().append(text);
            }
        }
        self.sink.output(id, text);
    }

    fn answer_cursor_query(&self, id: &str, gen: u64) {
        let mut g = self.inner.lock().unwrap();
        if let Some(run) = g.runs.get_mut(id).filter(|r| r.gen == gen) {
            let _ = run.writer.write_all(b"\x1b[1;1R");
            let _ = run.writer.flush();
        }
    }

    /// Update a live run (only if it is still the same generation) and notify.
    fn update(&self, id: &str, gen: u64, state: Option<RunState>, url: Option<String>) {
        let _guard = self.operations.lock().unwrap();
        let ev = {
            let mut g = self.inner.lock().unwrap();
            let Some(run) = g.runs.get_mut(id).filter(|r| r.gen == gen) else {
                return;
            };
            let mut changed = false;
            if let Some(s) = state {
                // never move out of Stopping back to Running
                if run.state != RunState::Stopping && run.state != s {
                    run.state = s;
                    changed = true;
                }
            }
            if url.is_some() && run.url != url {
                run.url = url;
                changed = true;
            }
            if !changed {
                return;
            }
            StateEvent {
                id: id.to_string(),
                state: run.state,
                url: run.url.clone(),
                pid: run.pid,
                exit_code: None,
            }
        };
        self.emit_state(ev);
    }

    pub fn start(&self, spec: &LaunchSpec) -> Result<()> {
        let queue = self.operations.lock().unwrap();
        if queue.contains_key(&spec.id) {
            return Err(anyhow!("Already queued"));
        }
        self.start_locked(spec)
    }

    fn check_admission(&self) -> Result<()> {
        if self.closing.load(Ordering::Acquire) {
            return Err(anyhow!("The process manager is shutting down"));
        }
        Ok(())
    }

    fn check_cleanup(&self, id: &str) -> Result<()> {
        #[cfg(unix)]
        {
            let mut g = self.inner.lock().unwrap();
            if let Some(&pid) = g.cleanup_failed.get(id) {
                if group_exists(pid) {
                    return Err(anyhow!("Process group {pid} for {id} has not exited"));
                }
                g.cleanup_failed.remove(id);
            }
        }
        #[cfg(not(unix))]
        let _ = id;
        Ok(())
    }

    fn start_locked(&self, spec: &LaunchSpec) -> Result<()> {
        self.check_admission()?;
        self.check_cleanup(&spec.id)?;
        if self.is_active(&spec.id) {
            return Err(anyhow!("already running"));
        }
        let ready = spec.ready_pattern.as_deref().map(Regex::new).transpose()?;
        let url_re = spec.url_pattern.as_deref().map(Regex::new).transpose()?;

        let pair = native_pty_system().openpty(PtySize {
            rows: 50,
            cols: LOG_COLS,
            pixel_width: 0,
            pixel_height: 0,
        })?;
        let mut cmd = CommandBuilder::new(&spec.program);
        cmd.args(&spec.args);
        cmd.cwd(&spec.cwd);
        for (k, v) in &spec.env {
            cmd.env(k, v);
        }
        let mut reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;
        let mut child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| anyhow!("could not start `{}`: {e}", spec.program))?;
        drop(pair.slave);
        let pid = child.process_id();
        let killer = child.clone_killer();
        #[cfg(windows)]
        let job = Job::adopt(child.as_raw_handle());
        #[cfg(not(windows))]
        let job: Option<Job> = None;

        let gen = {
            let mut g = self.inner.lock().unwrap();
            g.next_gen += 1;
            let gen = g.next_gen;
            g.buffers.insert(spec.id.clone(), History::default());
            g.runs.insert(
                spec.id.clone(),
                Run {
                    gen,
                    state: if ready.is_some() {
                        RunState::Starting
                    } else {
                        RunState::Running
                    },
                    url: None,
                    pid,
                    writer,
                    _master: pair.master,
                    killer,
                    job,
                },
            );
            gen
        };
        let initial = if ready.is_some() {
            RunState::Starting
        } else {
            RunState::Running
        };
        self.emit_state(StateEvent {
            id: spec.id.clone(),
            state: initial,
            pid,
            url: None,
            exit_code: None,
        });
        self.emit_output(
            &spec.id,
            gen,
            &format!("\x1b[2m$ {}\x1b[0m\r\n", spec.program),
        );

        // Reader: stream output, detect readiness and URL.
        let m = self.clone();
        let (id, template) = (spec.id.clone(), spec.url_template.clone());
        let (drained, drain) = std::sync::mpsc::channel::<()>();
        std::thread::spawn(move || {
            let _done = drained;
            let mut buf = [0u8; 8192];
            let mut carry: Vec<u8> = Vec::new();
            let mut line = String::new();
            loop {
                let n = match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                carry.extend_from_slice(&buf[..n]);
                let valid = match std::str::from_utf8(&carry) {
                    Ok(_) => carry.len(),
                    Err(e) if e.error_len().is_none() => e.valid_up_to(), // incomplete tail: wait for more
                    Err(_) => carry.len(),
                };
                let text = String::from_utf8_lossy(&carry[..valid]);
                if text.is_empty() {
                    continue;
                }
                // ConPTY asks for the cursor position on startup and holds back all
                // output until it gets an answer. The console is read-only, so reply here.
                if cfg!(windows) && text.contains("\x1b[6n") {
                    m.answer_cursor_query(&id, gen);
                }
                m.emit_output(&id, gen, &text);
                if ready.is_some() || url_re.is_some() {
                    line.push_str(&text);
                }
                carry.drain(..valid);
                if line.is_empty() {
                    continue;
                }
                if let Some(end) = line.rfind('\n') {
                    for l in line[..=end].split_inclusive('\n') {
                        let plain = ansi_re().replace_all(l, "");
                        if let Some(re) = &url_re {
                            if let Some(c) = re.captures(&plain) {
                                let cap = c.get(1).map(|x| x.as_str()).unwrap_or("");
                                let url = template.as_deref().unwrap_or("{1}").replace("{1}", cap);
                                m.update(&id, gen, None, Some(url));
                            }
                        }
                        if ready.as_ref().is_some_and(|re| re.is_match(&plain)) {
                            m.update(&id, gen, Some(RunState::Running), None);
                        }
                    }
                    line.drain(..=end);
                }
                if line.len() > 16_384 {
                    line.clear();
                }
            }
        });

        // Monitor: wait for exit, then publish the final state.
        let m = self.clone();
        let id = spec.id.clone();
        std::thread::spawn(move || {
            let code = child.wait().map(|s| s.exit_code() as i32).unwrap_or(-1);
            // The session leader can exit while a worker still owns the PTY.
            #[cfg(unix)]
            let survived = pid.is_some_and(|pid| {
                kill_tree(pid);
                let end = Instant::now() + Duration::from_secs(1);
                while group_exists(pid) {
                    if Instant::now() >= end {
                        return true;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                false
            });
            #[cfg(windows)]
            let survived = false;
            let _ = drain.recv_timeout(Duration::from_millis(300));
            let _guard = m.operations.lock().unwrap();
            let Some(stopped_by_user) = m
                .inner
                .lock()
                .unwrap()
                .runs
                .get(&id)
                .filter(|r| r.gen == gen)
                .map(|r| r.state == RunState::Stopping)
            else {
                return;
            };
            if survived {
                #[cfg(unix)]
                if let Some(pid) = pid {
                    m.inner
                        .lock()
                        .unwrap()
                        .cleanup_failed
                        .insert(id.clone(), pid);
                }
                m.sink
                    .error(&format!("Process group for {id} did not exit"));
            }
            let state = if !survived && (stopped_by_user || code == 0) {
                RunState::Stopped
            } else {
                RunState::Crashed
            };
            let colour = if state == RunState::Crashed {
                "31"
            } else {
                "2"
            };
            let note = if survived {
                "cleanup failed".to_string()
            } else if stopped_by_user {
                "stopped".to_string()
            } else {
                format!("exited with code {code}")
            };
            m.emit_output(
                &id,
                gen,
                &format!("\r\n\x1b[{colour}m[process {note}]\x1b[0m\r\n"),
            );
            let run = m.inner.lock().unwrap().runs.remove(&id);
            drop(run);
            m.emit_state(StateEvent {
                id: id.clone(),
                state,
                pid: None,
                url: None,
                exit_code: Some(code),
            }); // closes the pseudo-terminal
        });
        Ok(())
    }

    /// Ask the app to stop (Ctrl+C); force-kill its process tree after the grace period.
    pub fn stop(&self, id: &str) {
        let mut ops = self.operations.lock().unwrap();
        Self::cancel(&mut ops, id);
        self.stop_locked(id);
    }

    fn cancel(ops: &mut HashMap<String, Batch>, id: &str) {
        if let Some(batch) = ops.remove(id) {
            batch.store(true, Ordering::Release);
            ops.retain(|_, b| !Arc::ptr_eq(b, &batch));
        }
    }

    fn stop_locked(&self, id: &str) {
        let (gen, pid, url) = {
            let mut g = self.inner.lock().unwrap();
            let Some(run) = g.runs.get_mut(id) else {
                return;
            };
            if run.state == RunState::Stopping {
                return;
            }
            run.state = RunState::Stopping;
            let _ = run.writer.write_all(&[0x03]);
            let _ = run.writer.flush();
            (run.gen, run.pid, run.url.clone())
        };
        self.emit_state(StateEvent {
            id: id.to_string(),
            state: RunState::Stopping,
            pid,
            url,
            exit_code: None,
        });
        let m = self.clone();
        let id = id.to_string();
        std::thread::spawn(move || {
            if m.wait_gone(&id, gen, m.grace) {
                return;
            }
            let mut g = m.inner.lock().unwrap();
            if let Some(run) = g.runs.get_mut(&id).filter(|r| r.gen == gen) {
                if let Some(pid) = pid {
                    kill_tree(pid);
                }
                if let Some(job) = &run.job {
                    job.terminate();
                }
                let _ = run.killer.kill();
            }
        });
    }

    fn wait_gone(&self, id: &str, gen: u64, timeout: Duration) -> bool {
        let end = Instant::now() + timeout;
        while Instant::now() < end {
            if !self
                .inner
                .lock()
                .unwrap()
                .runs
                .get(id)
                .is_some_and(|r| r.gen == gen)
            {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    /// Block until the app is no longer active (or the timeout passes).
    pub fn wait_stopped(&self, id: &str, timeout: Duration) -> bool {
        let end = Instant::now() + timeout;
        while self.is_active(id) {
            if Instant::now() >= end {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        true
    }

    pub fn restart(&self, spec: &LaunchSpec) -> Result<()> {
        let ticket: Batch = Arc::default();
        {
            let mut ops = self.operations.lock().unwrap();
            self.check_admission()?;
            Self::cancel(&mut ops, &spec.id);
            self.stop_locked(&spec.id);
            ops.insert(spec.id.clone(), ticket.clone());
        }
        let stopped = self.wait_stopped(&spec.id, self.grace + Duration::from_secs(5));
        let mut ops = self.operations.lock().unwrap();
        if ticket.load(Ordering::Acquire) {
            return Err(anyhow!("Restart cancelled"));
        }
        ops.remove(&spec.id);
        if !stopped {
            return Err(anyhow!("Timed out stopping app"));
        }
        self.start_locked(spec)
    }

    pub fn stop_all(&self) {
        if let Err(e) = self.stop_everything() {
            self.sink.error(&e.to_string())
        }
    }
    /// Close admission before cancelling pending starts. A failed shutdown can be retried.
    pub fn shutdown(&self) -> Result<()> {
        if self.closing.swap(true, Ordering::AcqRel) {
            return Err(anyhow!("Shutdown already in progress"));
        }
        let result = self.stop_everything();
        if result.is_err() {
            self.closing.store(false, Ordering::Release);
        }
        result
    }

    pub fn stop_everything(&self) -> Result<()> {
        let ids = {
            let mut ops = self.operations.lock().unwrap();
            for (_, ticket) in ops.drain() {
                ticket.store(true, Ordering::Release);
            }
            let ids: Vec<_> = self.inner.lock().unwrap().runs.keys().cloned().collect();
            for id in &ids {
                self.stop_locked(id);
            }
            ids
        };
        let end = Instant::now() + self.grace + Duration::from_secs(5);
        for id in ids {
            if !self.wait_stopped(&id, end.saturating_duration_since(Instant::now())) {
                return Err(anyhow!("Timed out stopping {id}"));
            }
        }
        #[cfg(unix)]
        {
            let failed: Vec<_> = self
                .inner
                .lock()
                .unwrap()
                .cleanup_failed
                .keys()
                .cloned()
                .collect();
            for id in failed {
                self.check_cleanup(&id)?;
            }
        }
        Ok(())
    }

    pub fn start_many(&self, specs: Vec<LaunchSpec>, wait: bool) {
        if let Err(e) = self.schedule(specs, wait) {
            self.sink.error(&e.to_string())
        }
    }

    pub fn schedule(&self, specs: Vec<LaunchSpec>, wait: bool) -> Result<()> {
        let ticket: Batch = Arc::default();
        {
            let mut ops = self.operations.lock().unwrap();
            self.check_admission()?;
            let mut seen = std::collections::HashSet::new();
            if specs
                .iter()
                .any(|s| !seen.insert(&s.id) || ops.contains_key(&s.id) || self.is_active(&s.id))
            {
                return Err(anyhow!("A configuration is already queued or active"));
            }
            for s in &specs {
                ops.insert(s.id.clone(), ticket.clone());
            }
        }
        let m = self.clone();
        std::thread::spawn(move || {
            for spec in specs {
                {
                    let _guard = m.operations.lock().unwrap();
                    if ticket.load(Ordering::Acquire) {
                        break;
                    }
                    if let Err(e) = m.start_locked(&spec) {
                        m.sink.error(&format!("Launch sequence stopped. {e}"));
                        break;
                    }
                }
                if wait {
                    let end = Instant::now() + Duration::from_secs(180);
                    while !ticket.load(Ordering::Acquire)
                        && Instant::now() < end
                        && m.state(&spec.id)
                            .is_some_and(|e| e.state == RunState::Starting)
                    {
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    if ticket.load(Ordering::Acquire) {
                        break;
                    }
                    if !m
                        .state(&spec.id)
                        .is_some_and(|e| e.state == RunState::Running)
                    {
                        m.sink.error(&format!(
                            "Launch sequence stopped. {} exited or timed out before readiness.",
                            spec.id
                        ));
                        break;
                    }
                }
            }
            m.operations
                .lock()
                .unwrap()
                .retain(|_, b| !Arc::ptr_eq(b, &ticket));
        });
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct Collect {
        out: Mutex<String>,
        states: Mutex<Vec<StateEvent>>,
    }
    impl Sink for Collect {
        fn output(&self, _id: &str, data: &str) {
            self.out.lock().unwrap().push_str(data);
        }
        fn state(&self, ev: &StateEvent) {
            self.states.lock().unwrap().push(ev.clone());
        }
    }

    fn spec(script: &str, ready: Option<&str>) -> LaunchSpec {
        LaunchSpec {
            id: "t".into(),
            program: "sh".into(),
            args: vec!["-c".into(), script.into()],
            cwd: "/tmp".into(),
            env: BTreeMap::new(),
            ready_pattern: ready.map(String::from),
            url_pattern: Some(r"Local:\s+(\S+)".into()),
            url_template: Some("{1}".into()),
            display: format!("sh -c {script}"),
        }
    }

    fn wait_for(mut f: impl FnMut() -> bool) -> bool {
        let end = Instant::now() + Duration::from_secs(10);
        while Instant::now() < end {
            if f() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    fn setup(grace_ms: u64) -> (Manager, Arc<Collect>) {
        let sink = Arc::new(Collect::default());
        (
            Manager::new(sink.clone()).with_grace(Duration::from_millis(grace_ms)),
            sink,
        )
    }

    fn last_state(m: &Manager) -> Option<RunState> {
        m.state("t").map(|e| e.state)
    }

    #[test]
    fn captures_output_and_clean_exit() {
        let (m, sink) = setup(2000);
        m.start(&spec("printf '\\033[32mhello\\033[0m\\n'", None))
            .unwrap();
        assert!(wait_for(|| last_state(&m) == Some(RunState::Stopped)));
        let out = sink.out.lock().unwrap().clone();
        assert!(out.contains("\x1b[32mhello"), "ANSI preserved: {out:?}");
        assert!(m.buffer("t").contains("hello"));
    }

    #[test]
    fn ready_and_url_detection_then_graceful_stop() {
        let (m, _s) = setup(3000);
        m.start(&spec(
            "echo 'Local:   http://localhost:3000/'; echo ready-go; sleep 30",
            Some("ready-go"),
        ))
        .unwrap();
        assert!(wait_for(|| last_state(&m) == Some(RunState::Running)));
        assert_eq!(
            m.state("t").unwrap().url.as_deref(),
            Some("http://localhost:3000/")
        );
        let t = Instant::now();
        m.stop("t");
        assert!(wait_for(|| last_state(&m) == Some(RunState::Stopped)));
        assert!(
            t.elapsed() < Duration::from_secs(3),
            "Ctrl+C should stop it before the grace period"
        );
    }

    #[test]
    fn stubborn_process_is_force_killed() {
        let (m, _s) = setup(300);
        m.start(&spec("trap '' INT; echo up; sleep 30", Some("up")))
            .unwrap();
        assert!(wait_for(|| last_state(&m) == Some(RunState::Running)));
        m.stop("t");
        assert!(wait_for(|| last_state(&m) == Some(RunState::Stopped)));
    }

    #[test]
    fn nonzero_exit_is_a_crash() {
        let (m, _s) = setup(1000);
        m.start(&spec("exit 3", None)).unwrap();
        assert!(wait_for(|| last_state(&m) == Some(RunState::Crashed)));
        assert_eq!(m.state("t").unwrap().exit_code, Some(3));
    }

    #[test]
    fn restart_and_double_start() {
        let (m, _s) = setup(1000);
        let s = spec("echo up; sleep 30", Some("up"));
        m.start(&s).unwrap();
        assert!(m.start(&s).is_err());
        assert!(wait_for(|| last_state(&m) == Some(RunState::Running)));
        m.restart(&s).unwrap();
        assert!(wait_for(|| last_state(&m) == Some(RunState::Running)));
        m.stop_all();
        assert!(!m.is_active("t"));
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use crate::launch;
    use crate::model::{App, LaunchConfig};
    use crate::profiles::{builtin, SPRING_BOOT};

    struct Ignore;
    impl Sink for Ignore {
        fn output(&self, _id: &str, _data: &str) {}
        fn state(&self, _ev: &StateEvent) {}
    }

    /// Covers both ways a launch used to fail on Windows: ConPTY holding back
    /// output, and `cmd /C` mangling a wrapper path that contains spaces.
    #[test]
    fn runs_wrapper_in_folder_with_spaces() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("my app");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("mvnw.cmd"), "@echo wrapper-ran\r\n").unwrap();
        let cfg = LaunchConfig {
            id: "t".into(),
            name: "t".into(),
            folder: String::new(),
            profile_id: SPRING_BOOT.into(),
            values: [("jvmArgs".to_string(), "-Da=1 -Db=2".into())].into(),
            targets: Default::default(),
            extra_env: Default::default(),
        };
        let app = App {
            id: "t".into(),
            name: "t".into(),
            path: dir.to_string_lossy().to_string(),
            configs: vec![cfg.clone()],
            wait_for_ready: true,
        };
        let profile = builtin().into_iter().find(|p| p.id == SPRING_BOOT).unwrap();
        let m = Manager::new(Arc::new(Ignore));
        m.start(&launch::build(&app, &cfg, &profile, true).unwrap())
            .unwrap();
        let done = m.wait_stopped("t", Duration::from_secs(20));
        let out = m.buffer("t");
        m.stop_all();
        assert!(done && out.matches("wrapper-ran").count() >= 1, "{out:?}");
    }
}

#[cfg(test)]
mod history_tests {
    use super::*;

    #[test]
    fn long_utf8_records_keep_their_tail_and_only_unread_bytes_are_returned() {
        let mut h = History::default();
        h.append(&"é".repeat(BUFFER_CAP / 2));
        let first = h.page("");
        h.append("remaining🦀\n");
        let page = h.page(&first.cursor);
        assert_eq!(page.data, "remaining🦀\n");
        assert!(!page.reset);
        assert!(h.text.len() <= BUFFER_CAP && h.text.len() > BUFFER_CAP / 2);
        assert!(h.page("invalid").reset);
        assert!(h.page(&format!("{}:{}", h.epoch, h.next + 1)).reset);
        assert!(History::default().page(&page.cursor).reset);
    }
}
