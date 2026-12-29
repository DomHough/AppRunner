//! Background host: a small headless process that owns the launched apps (and their
//! pseudo-terminals) so they survive the launcher closing or updating. The launcher talks to it
//! over a loopback TCP socket with newline-delimited JSON and, when it starts again, reattaches:
//! the host replays state and serves console history on demand.
//!
//! `Hello` and `Welcome`/`Reject` form the version handshake and must stay stable across versions;
//! everything after is only spoken between hosts and launchers with the same `PROTOCOL`.

use crate::launch::LaunchSpec;
use crate::process::{LogPage, Manager, RunState, Runner, Sink, StateEvent};
use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, sync_channel, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const PROTOCOL: u32 = 2;
const FILE: &str = "host.json";

/// Where a running host announces itself.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostFile {
    pub port: u16,
    pub token: String,
    pub pid: u32,
    pub protocol: u32,
    pub sha: String,
}

pub fn read_file(dir: &Path) -> Option<HostFile> {
    serde_json::from_str(&std::fs::read_to_string(dir.join(FILE)).ok()?).ok()
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
enum Request {
    Hello {
        token: String,
        protocol: u32,
    },
    Start {
        spec: LaunchSpec,
    },
    Stop {
        id: String,
    },
    Restart {
        spec: LaunchSpec,
    },
    StartMany {
        specs: Vec<LaunchSpec>,
        wait_for_ready: bool,
    },
    StopAll,
    ReadLog {
        id: String,
        cursor: String,
    },
    ClearLog {
        id: String,
    },
    Forget {
        id: String,
    },
    /// Stop every app, then exit the host.
    Shutdown,
}

#[derive(Serialize, Deserialize)]
struct Envelope {
    rid: u64,
    #[serde(flatten)]
    req: Request,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Snapshot {
    states: Vec<StateEvent>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "msg", rename_all = "camelCase")]
enum Msg {
    Welcome {
        protocol: u32,
        sha: String,
        snapshot: Snapshot,
    },
    Reject {
        protocol: u32,
        sha: String,
        reason: String,
    },
    Reply {
        rid: u64,
        error: Option<String>,
        page: Option<LogPage>,
    },
    Error {
        message: String,
    },
    Removed {
        id: String,
    },
    State {
        ev: StateEvent,
    },
}

fn line(msg: &Msg) -> String {
    let mut s = serde_json::to_string(msg).unwrap_or_default();
    s.push('\n');
    s
}

fn active(s: RunState) -> bool {
    matches!(
        s,
        RunState::Starting | RunState::Running | RunState::Stopping
    )
}

// Only state and control messages are pushed. Logs are paged on demand
// from the manager, so a disconnected or slow client never queues PTY data.
#[derive(Default)]
struct Hub {
    inner: Mutex<HubInner>,
}

#[derive(Default)]
struct HubInner {
    clients: Vec<(u64, SyncSender<String>, TcpStream)>,
    next_client: u64,
    snapshot: Snapshot,
}

impl Hub {
    fn broadcast(g: &mut HubInner, text: String) {
        g.clients.retain(|(_, tx, stream)| {
            if tx.try_send(text.clone()).is_ok() {
                return true;
            }
            let _ = stream.shutdown(std::net::Shutdown::Both);
            false
        });
    }
    fn attach(
        &self,
        stream: TcpStream,
        tx: SyncSender<String>,
        welcome: impl FnOnce(Snapshot) -> String,
    ) -> u64 {
        let mut g = self.inner.lock().unwrap();
        let _ = tx.send(welcome(g.snapshot.clone()));
        g.next_client += 1;
        let id = g.next_client;
        g.clients.push((id, tx, stream));
        id
    }
    fn detach(&self, id: u64) {
        self.inner
            .lock()
            .unwrap()
            .clients
            .retain(|(c, _, _)| *c != id);
    }
    fn clients(&self) -> usize {
        self.inner.lock().unwrap().clients.len()
    }
    fn busy(&self) -> bool {
        self.inner
            .lock()
            .unwrap()
            .snapshot
            .states
            .iter()
            .any(|s| active(s.state))
    }
}

impl Sink for Hub {
    fn output(&self, _id: &str, _data: &str) {}
    fn error(&self, message: &str) {
        Self::broadcast(
            &mut self.inner.lock().unwrap(),
            line(&Msg::Error {
                message: message.into(),
            }),
        );
    }
    fn state(&self, ev: &StateEvent) {
        let mut g = self.inner.lock().unwrap();
        match g.snapshot.states.iter_mut().find(|s| s.id == ev.id) {
            Some(slot) => *slot = ev.clone(),
            None => g.snapshot.states.push(ev.clone()),
        }
        Self::broadcast(&mut g, line(&Msg::State { ev: ev.clone() }));
    }
}

pub struct HostOptions {
    pub dir: PathBuf,
    pub sha: String,
    /// The host exits this long after the last app stopped and the last launcher detached.
    pub idle_exit: Duration,
}

/// Runs the host until it is shut down or idle. Returns without error if another host already runs.
pub fn run_host(opts: HostOptions) -> Result<()> {
    std::fs::create_dir_all(&opts.dir)?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(opts.dir.join("host.lock"))?;
    if lock.try_lock().is_err() || !matches!(connect(&opts.dir), Err(ConnectError::NoHost)) {
        return Ok(()); // another host is already serving this folder
    }
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let token = uuid::Uuid::new_v4().to_string();
    let file = HostFile {
        port: listener.local_addr()?.port(),
        token: token.clone(),
        pid: std::process::id(),
        protocol: PROTOCOL,
        sha: opts.sha.clone(),
    };
    let tmp = opts.dir.join(format!("host.{token}.tmp"));
    crate::config::write_private(&tmp, serde_json::to_string(&file)?.as_bytes())?;
    std::fs::rename(&tmp, opts.dir.join(FILE))?;

    let hub = Arc::new(Hub::default());
    let manager = Manager::new(hub.clone());
    let quit = Arc::new(AtomicBool::new(false));
    let accepting = {
        let (hub, manager, quit, sha) =
            (hub.clone(), manager.clone(), quit.clone(), opts.sha.clone());
        std::thread::spawn(move || {
            while !quit.load(Ordering::Acquire) {
                let Ok((stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                };
                if quit.load(Ordering::Acquire) {
                    break;
                }
                let (hub, manager, quit, token, sha) = (
                    hub.clone(),
                    manager.clone(),
                    quit.clone(),
                    token.clone(),
                    sha.clone(),
                );
                std::thread::spawn(move || {
                    let _ = serve(stream, &hub, &manager, &quit, &token, &sha);
                });
            }
        })
    };
    let mut idle_since = Instant::now();
    while !quit.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(200));
        if hub.clients() > 0 || hub.busy() {
            idle_since = Instant::now();
        } else if idle_since.elapsed() > opts.idle_exit {
            break;
        }
    }
    quit.store(true, Ordering::Release);
    // Wake a blocking accept once on shutdown instead of polling the socket.
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, file.port));
    if TcpStream::connect_timeout(&addr, Duration::from_secs(1)).is_ok() {
        let _ = accepting.join();
    }
    // Only remove our own announcement (a newer host may have replaced it).
    if read_file(&opts.dir).is_some_and(|f| f.token == file.token) {
        let _ = std::fs::remove_file(opts.dir.join(FILE));
    }
    Ok(())
}

fn serve(
    stream: TcpStream,
    hub: &Arc<Hub>,
    manager: &Manager,
    quit: &Arc<AtomicBool>,
    token: &str,
    sha: &str,
) -> Result<()> {
    let _ = stream.set_nodelay(true);
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut first = String::new();
    reader.read_line(&mut first)?;
    let hello: Envelope = serde_json::from_str(&first)?;
    let Request::Hello {
        token: given,
        protocol,
    } = hello.req
    else {
        bail!("expected hello")
    };
    let mut out = stream.try_clone()?;
    if given != token {
        bail!("bad token");
    }
    if protocol != PROTOCOL {
        let reason = format!("host speaks protocol {PROTOCOL}, launcher {protocol}");
        out.write_all(
            line(&Msg::Reject {
                protocol: PROTOCOL,
                sha: sha.into(),
                reason,
            })
            .as_bytes(),
        )?;
        return Ok(());
    }
    // Clear it on the reader's socket too: on Windows a cloned stream keeps its own timeout.
    reader.get_ref().set_read_timeout(None)?;
    stream.set_read_timeout(None)?;
    out.set_write_timeout(Some(Duration::from_secs(5)))?;
    let (tx, rx) = sync_channel::<String>(32);
    let me = hub.attach(stream.try_clone()?, tx.clone(), |snapshot| {
        line(&Msg::Welcome {
            protocol: PROTOCOL,
            sha: sha.into(),
            snapshot,
        })
    });
    let writer = std::thread::spawn(move || {
        for text in rx {
            if out.write_all(text.as_bytes()).is_err() {
                let _ = out.shutdown(std::net::Shutdown::Both);
                break;
            }
        }
    });
    let reply = move |tx: &SyncSender<String>, rid: u64, r: Result<()>| {
        let _ = tx.send(line(&Msg::Reply {
            rid,
            page: None,
            error: r.err().map(|e| e.to_string()),
        }));
    };
    let mut buf = String::new();
    loop {
        buf.clear();
        if !matches!(reader.read_line(&mut buf),Ok(n) if n>0) {
            break;
        }
        let Ok(env) = serde_json::from_str::<Envelope>(&buf) else {
            continue;
        };
        let (tx, m, rid) = (tx.clone(), manager.clone(), env.rid);
        match env.req {
            Request::Start { spec } => reply(&tx, rid, m.start(&spec)),
            Request::Stop { id } => {
                m.stop(&id);
                reply(&tx, rid, Ok(()));
            }
            Request::StartMany {
                specs,
                wait_for_ready,
            } => {
                reply(&tx, rid, m.schedule(specs, wait_for_ready));
            }
            // these wait for processes to exit, so they must not block the connection
            Request::ReadLog { id, cursor } => match m.read_log(&id, &cursor) {
                Ok(page) => {
                    let _ = tx.send(line(&Msg::Reply {
                        rid,
                        error: None,
                        page: Some(page),
                    }));
                }
                Err(e) => reply(&tx, rid, Err(e)),
            },
            Request::ClearLog { id } => reply(&tx, rid, m.clear_log(&id)),
            Request::Forget { id } => {
                let hub = hub.clone();
                std::thread::spawn(move || {
                    let result = m.forget(&id);
                    if result.is_ok() {
                        let mut g = hub.inner.lock().unwrap();
                        g.snapshot.states.retain(|s| s.id != id);
                        Hub::broadcast(&mut g, line(&Msg::Removed { id }));
                    }
                    reply(&tx, rid, result);
                });
            }
            Request::Restart { spec } => {
                std::thread::spawn(move || reply(&tx, rid, m.restart(&spec)));
            }
            Request::StopAll => {
                std::thread::spawn(move || {
                    reply(&tx, rid, m.stop_everything());
                });
            }
            Request::Shutdown => {
                let quit = quit.clone();
                std::thread::spawn(move || {
                    if let Err(e) = m.shutdown() {
                        reply(&tx, rid, Err(e));
                        return;
                    }
                    reply(&tx, rid, Ok(()));
                    std::thread::sleep(Duration::from_millis(100));
                    quit.store(true, Ordering::SeqCst);
                });
            }
            Request::Hello { .. } => {}
        }
    }
    hub.detach(me);
    drop(tx);
    let _ = writer.join();
    Ok(())
}

// ---------------------------------------------------------------- client

#[derive(Debug)]
pub enum ConnectError {
    /// No host is running (or the announcement is stale).
    NoHost,
    /// A host runs but speaks another protocol; its apps cannot be adopted.
    Incompatible {
        sha: String,
        reason: String,
        file: HostFile,
    },
    Other(String),
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoHost => write!(f, "no background host is running"),
            Self::Incompatible { reason, .. } => {
                write!(f, "an incompatible background host is running ({reason})")
            }
            Self::Other(e) => write!(f, "{e}"),
        }
    }
}

struct Attached {
    stream: TcpStream,
    reader: BufReader<TcpStream>,
    snapshot: Snapshot,
}

fn connect(dir: &Path) -> Result<Attached, ConnectError> {
    handshake(read_file(dir).ok_or(ConnectError::NoHost)?, PROTOCOL)
}

fn handshake(file: HostFile, protocol: u32) -> Result<Attached, ConnectError> {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, file.port));
    let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2))
        .map_err(|_| ConnectError::NoHost)?;
    let _ = stream.set_nodelay(true);
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let other = |e: &dyn std::fmt::Display| ConnectError::Other(e.to_string());
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| other(&e))?;
    let mut reader = BufReader::new(stream.try_clone().map_err(|e| other(&e))?);
    let hello = serde_json::to_string(&Envelope {
        rid: 0,
        req: Request::Hello {
            token: file.token.clone(),
            protocol,
        },
    })
    .unwrap();
    (&stream)
        .write_all(format!("{hello}\n").as_bytes())
        .map_err(|e| other(&e))?;
    let mut first = String::new();
    match reader.read_line(&mut first) {
        // closed or garbled: whatever listens there is not a host of ours
        Ok(0) => return Err(ConnectError::NoHost),
        Err(e) => return Err(other(&e)),
        Ok(_) => {}
    }
    match serde_json::from_str::<Msg>(&first) {
        Ok(Msg::Welcome {
            snapshot,
            protocol: answer,
            sha,
        }) if answer == protocol && sha == file.sha => {
            // Clear it on the reader's socket too: on Windows a cloned stream keeps its own timeout.
            reader
                .get_ref()
                .set_read_timeout(None)
                .map_err(|e| other(&e))?;
            stream.set_read_timeout(None).map_err(|e| other(&e))?;
            Ok(Attached {
                stream,
                reader,
                snapshot,
            })
        }
        Ok(Msg::Reject { sha, reason, .. }) => {
            Err(ConnectError::Incompatible { sha, reason, file })
        }
        _ => Err(ConnectError::Incompatible {
            sha: file.sha.clone(),
            reason: "unrecognised reply".into(),
            file,
        }),
    }
}

/// Starts `exe --host --dir <dir> --sha <sha>` fully detached from this process.
pub fn spawn_host(exe: &Path, dir: &Path, sha: &str) -> Result<()> {
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--host")
        .arg("--dir")
        .arg(dir)
        .arg("--sha")
        .arg(sha);
    cmd.current_dir(dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB
        cmd.creation_flags(0x0000_0008 | 0x0000_0200 | 0x0800_0000 | 0x0100_0000);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd.spawn()
        .map_err(|e| anyhow!("could not start the background host: {e}"))?;
    Ok(())
}

/// Never signal a PID from a mutable announcement. Protocol 1 supports
/// authenticated shutdown and can be retired without adopting its apps.
pub fn retire_legacy(dir: &Path, expected: &HostFile) -> Result<()> {
    let file = read_file(dir).ok_or_else(|| anyhow!("Host no longer running"))?;
    if file.token != expected.token
        || file.pid != expected.pid
        || file.port != expected.port
        || file.protocol != 1
        || file.sha != expected.sha
    {
        bail!("Background host changed or has an unsupported protocol. Reopen AppRunner.")
    }
    let mut peer = handshake(file, 1).map_err(|e| anyhow!("{e}"))?;
    peer.reader
        .get_ref()
        .set_read_timeout(Some(Duration::from_secs(30)))?;
    let request = serde_json::to_string(&Envelope {
        rid: 1,
        req: Request::Shutdown,
    })?;
    writeln!(peer.stream, "{request}")?;
    let mut buf = String::new();
    let until = Instant::now() + Duration::from_secs(30);
    while Instant::now() < until {
        buf.clear();
        if peer.reader.read_line(&mut buf)? == 0 {
            break;
        }
        if let Ok(Msg::Reply { rid: 1, error, .. }) = serde_json::from_str(&buf) {
            if let Some(e) = error {
                bail!("{e}")
            }
            return Ok(());
        }
    }
    bail!("The old host did not confirm shutdown")
}

type Response = std::result::Result<Option<LogPage>, String>;

struct Conn {
    stream: Mutex<TcpStream>,
    pending: Arc<Mutex<HashMap<u64, Sender<Response>>>>,
    alive: Arc<AtomicBool>,
}

#[derive(Default)]
struct Mirror {
    states: HashMap<String, StateEvent>,
}

struct Shared {
    sink: Arc<dyn Sink>,
    mirror: Mutex<Mirror>,
    conn: Mutex<Option<Arc<Conn>>>,
    next_rid: AtomicU64,
    dir: PathBuf,
    exe: PathBuf,
    sha: String,
}

impl Drop for Shared {
    fn drop(&mut self) {
        if let Some(conn) = self.conn.get_mut().unwrap().take() {
            let _ = conn
                .stream
                .lock()
                .unwrap()
                .shutdown(std::net::Shutdown::Both);
        }
    }
}

/// A [`Runner`] backed by the background host. It mirrors state and reads log pages on demand.
#[derive(Clone)]
pub struct RemoteManager(Arc<Shared>);

impl RemoteManager {
    /// Attaches to the host in `dir`, starting one from `exe` if none runs.
    pub fn attach(
        dir: PathBuf,
        exe: PathBuf,
        sha: String,
        sink: Arc<dyn Sink>,
    ) -> Result<Self, ConnectError> {
        let m = Self(Arc::new(Shared {
            sink,
            mirror: Mutex::default(),
            conn: Mutex::default(),
            next_rid: AtomicU64::new(1),
            dir,
            exe,
            sha,
        }));
        m.ensure()?;
        Ok(m)
    }

    fn ensure(&self) -> Result<Arc<Conn>, ConnectError> {
        let mut slot = self.0.conn.lock().unwrap();
        if let Some(c) = slot.as_ref().filter(|c| c.alive.load(Ordering::SeqCst)) {
            return Ok(c.clone());
        }
        let attached = match connect(&self.0.dir) {
            Err(ConnectError::NoHost) => {
                spawn_host(&self.0.exe, &self.0.dir, &self.0.sha)
                    .map_err(|e| ConnectError::Other(e.to_string()))?;
                let end = Instant::now() + Duration::from_secs(15);
                loop {
                    std::thread::sleep(Duration::from_millis(100));
                    match connect(&self.0.dir) {
                        Err(ConnectError::NoHost) if Instant::now() < end => continue,
                        Err(ConnectError::NoHost) => {
                            return Err(ConnectError::Other(
                                "the background host did not start".into(),
                            ))
                        }
                        other => break other?,
                    }
                }
            }
            other => other?,
        };
        let conn = Arc::new(Conn {
            stream: Mutex::new(attached.stream),
            pending: Arc::default(),
            alive: Arc::new(AtomicBool::new(true)),
        });
        // Adopt what the host already knows. Changes against what we showed before are announced.
        let before = {
            let mut mir = self.0.mirror.lock().unwrap();
            let before = std::mem::take(&mut mir.states);

            mir.states = attached
                .snapshot
                .states
                .iter()
                .map(|s| (s.id.clone(), s.clone()))
                .collect();
            before
        };
        for s in &attached.snapshot.states {
            if before.get(&s.id).map(|b| (b.state, &b.url)) != Some((s.state, &s.url))
                && !before.is_empty()
            {
                self.0.sink.state(s);
            }
        }
        let (me, c) = (Arc::downgrade(&self.0), conn.clone());
        let reader = attached.reader;
        std::thread::spawn(move || Self::read_loop(me, reader, c));
        *slot = Some(conn.clone());
        Ok(conn)
    }

    fn read_loop(
        parent: std::sync::Weak<Shared>,
        mut reader: BufReader<TcpStream>,
        conn: Arc<Conn>,
    ) {
        let mut buf = String::new();
        loop {
            buf.clear();
            if !matches!(reader.read_line(&mut buf), Ok(n) if n > 0) {
                break;
            }
            let Some(shared) = parent.upgrade() else {
                break;
            };
            match serde_json::from_str::<Msg>(&buf) {
                Ok(Msg::Error { message }) => shared.sink.error(&message),
                Ok(Msg::Removed { id }) => {
                    shared.mirror.lock().unwrap().states.remove(&id);
                }
                Ok(Msg::State { ev }) => {
                    shared
                        .mirror
                        .lock()
                        .unwrap()
                        .states
                        .insert(ev.id.clone(), ev.clone());
                    shared.sink.state(&ev);
                }
                Ok(Msg::Reply { rid, error, page }) => {
                    if let Some(tx) = conn.pending.lock().unwrap().remove(&rid) {
                        let _ = tx.send(error.map_or(Ok(page), Err));
                    }
                }
                _ => {}
            }
        }
        let Some(shared) = parent.upgrade() else {
            return;
        };
        // Publish the loss against this connection before adopting a new snapshot.
        let _slot = shared.conn.lock().unwrap();
        conn.alive.store(false, Ordering::SeqCst);
        for (_, tx) in conn.pending.lock().unwrap().drain() {
            let _ = tx.send(Err("lost the connection to the background host".into()));
        }
        // The host went away (a crash, or Terminate): its apps are gone with it.
        let lost: Vec<StateEvent> = {
            let mut mir = shared.mirror.lock().unwrap();
            let lost: Vec<_> = mir
                .states
                .values()
                .filter(|s| active(s.state))
                .map(|s| StateEvent {
                    id: s.id.clone(),
                    state: RunState::Crashed,
                    pid: None,
                    url: None,
                    exit_code: None,
                })
                .collect();
            for ev in &lost {
                mir.states.insert(ev.id.clone(), ev.clone());
            }
            lost
        };
        for ev in lost {
            shared.sink.output(
                &ev.id,
                "\r\n\x1b[31m[lost the connection to the background host]\x1b[0m\r\n",
            );
            shared.sink.state(&ev);
        }
    }

    fn call(&self, req: Request, timeout: Duration) -> Result<Option<LogPage>> {
        let conn = self.ensure().map_err(|e| anyhow!("{e}"))?;
        let rid = self.0.next_rid.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = channel();
        conn.pending.lock().unwrap().insert(rid, tx);
        let text = format!("{}\n", serde_json::to_string(&Envelope { rid, req })?);
        if let Err(e) = conn.stream.lock().unwrap().write_all(text.as_bytes()) {
            conn.pending.lock().unwrap().remove(&rid);
            bail!("could not reach the background host: {e}");
        }
        match rx.recv_timeout(timeout) {
            Ok(result) => result.map_err(|e| anyhow!("{e}")),
            Err(_) => {
                conn.pending.lock().unwrap().remove(&rid);
                bail!("The background host did not answer")
            }
        }
    }

    pub fn buffer(&self, id: &str) -> String {
        self.read_log(id, "").map(|p| p.data).unwrap_or_default()
    }
    pub fn shutdown(&self) -> Result<()> {
        self.call(Request::Shutdown, Duration::from_secs(30))
            .map(|_| ())
    }
}

const SHORT: Duration = Duration::from_secs(15);
const LONG: Duration = Duration::from_secs(60);

impl Runner for RemoteManager {
    fn state(&self, id: &str) -> Option<StateEvent> {
        self.0.mirror.lock().unwrap().states.get(id).cloned()
    }
    fn all_states(&self) -> Vec<StateEvent> {
        self.0
            .mirror
            .lock()
            .unwrap()
            .states
            .values()
            .cloned()
            .collect()
    }
    fn read_log(&self, id: &str, cursor: &str) -> Result<LogPage> {
        self.call(
            Request::ReadLog {
                id: id.into(),
                cursor: cursor.into(),
            },
            SHORT,
        )?
        .ok_or_else(|| anyhow!("Missing log page"))
    }
    fn clear_log(&self, id: &str) -> Result<()> {
        self.call(Request::ClearLog { id: id.into() }, SHORT)
            .map(|_| ())
    }
    fn forget(&self, id: &str) -> Result<()> {
        self.call(Request::Forget { id: id.into() }, LONG)
            .map(|_| ())
    }
    fn is_active(&self, id: &str) -> bool {
        self.state(id).is_some_and(|s| active(s.state))
    }
    fn pid(&self, id: &str) -> Option<u32> {
        self.state(id).and_then(|s| s.pid)
    }
    fn start(&self, spec: &LaunchSpec) -> Result<()> {
        self.call(Request::Start { spec: spec.clone() }, SHORT)
            .map(|_| ())
    }
    fn stop(&self, id: &str) -> Result<()> {
        self.call(Request::Stop { id: id.into() }, SHORT)
            .map(|_| ())
    }
    fn restart(&self, spec: &LaunchSpec) -> Result<()> {
        self.call(Request::Restart { spec: spec.clone() }, LONG)
            .map(|_| ())
    }
    fn shutdown(&self) -> Result<()> {
        RemoteManager::shutdown(self)
    }
    fn stop_all(&self) -> Result<()> {
        self.call(Request::StopAll, LONG).map(|_| ())
    }
    fn start_many(&self, specs: Vec<LaunchSpec>, wait_for_ready: bool) -> Result<()> {
        self.call(
            Request::StartMany {
                specs,
                wait_for_ready,
            },
            SHORT,
        )
        .map(|_| ())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct Collect {
        out: Mutex<String>,
    }
    impl Sink for Collect {
        fn output(&self, _id: &str, data: &str) {
            self.out.lock().unwrap().push_str(data);
        }
        fn state(&self, _ev: &StateEvent) {}
    }

    fn spec(id: &str, script: &str) -> LaunchSpec {
        LaunchSpec {
            id: id.into(),
            program: "sh".into(),
            args: vec!["-c".into(), script.into()],
            cwd: "/tmp".into(),
            env: BTreeMap::new(),
            ready_pattern: Some("ready-go".into()),
            url_pattern: None,
            url_template: None,
            display: script.into(),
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

    fn start_host(dir: &Path, idle: Duration) -> std::thread::JoinHandle<()> {
        let opts = HostOptions {
            dir: dir.to_path_buf(),
            sha: "test".into(),
            idle_exit: idle,
        };
        let h = std::thread::spawn(move || run_host(opts).unwrap());
        assert!(wait_for(|| read_file(dir).is_some()));
        h
    }

    fn client(dir: &Path) -> (RemoteManager, Arc<Collect>) {
        let sink = Arc::new(Collect::default());
        // `exe` is never used: a host is already running
        (
            RemoteManager::attach(
                dir.to_path_buf(),
                PathBuf::from("/nonexistent"),
                "test".into(),
                sink.clone(),
            )
            .unwrap(),
            sink,
        )
    }

    #[test]
    fn apps_survive_the_launcher_and_reattach_with_output() {
        let dir = tempfile::tempdir().unwrap();
        let host = start_host(dir.path(), Duration::from_secs(60));

        let (a, _) = client(dir.path());
        a.start(&spec("t", "echo first-line; echo ready-go; sleep 30"))
            .unwrap();
        assert!(wait_for(|| a
            .state("t")
            .is_some_and(|s| s.state == RunState::Running)));
        assert!(
            a.start(&spec("t", "true")).is_err(),
            "double start is refused"
        );
        // A second launcher attaching (as after a restart) is handed the host's current state.

        let (b, sink_b) = client(dir.path());
        assert!(
            wait_for(|| b.state("t").is_some_and(|s| s.state == RunState::Running)),
            "state restored"
        );
        assert!(
            b.buffer("t").contains("first-line"),
            "console restored: {:?}",
            b.buffer("t")
        );
        assert!(b.is_active("t"));
        drop(sink_b);
        b.stop("t").unwrap();
        assert!(wait_for(|| b
            .state("t")
            .is_some_and(|s| s.state == RunState::Stopped)));
        b.shutdown().unwrap();
        host.join().unwrap();
        assert!(
            read_file(dir.path()).is_none(),
            "host removes its announcement"
        );
    }

    #[test]
    fn shutdown_stops_apps_and_marks_them_lost() {
        let dir = tempfile::tempdir().unwrap();
        let host = start_host(dir.path(), Duration::from_secs(60));
        let (a, sink) = client(dir.path());
        a.start(&spec("t", "echo ready-go; sleep 30")).unwrap();
        assert!(wait_for(|| a.is_active("t")));
        a.shutdown().unwrap();
        host.join().unwrap();
        // the mirror learned the app ended (stopped by the host or lost with it), never "running"
        assert!(wait_for(|| !a.is_active("t")));
        let _ = sink;
    }

    #[test]
    fn idle_host_exits_and_stale_file_means_no_host() {
        let dir = tempfile::tempdir().unwrap();
        let host = start_host(dir.path(), Duration::from_millis(300));
        host.join().unwrap(); // nobody attached, nothing running
        assert!(read_file(dir.path()).is_none());
        std::fs::write(
            dir.path().join(FILE),
            serde_json::to_string(&HostFile {
                port: 1,
                token: "x".into(),
                pid: 1,
                protocol: PROTOCOL,
                sha: "old".into(),
            })
            .unwrap(),
        )
        .unwrap();
        assert!(matches!(connect(dir.path()), Err(ConnectError::NoHost)));
    }

    #[test]
    fn idle_timer_starts_after_the_last_client_drops() {
        let dir = tempfile::tempdir().unwrap();
        let host = start_host(dir.path(), Duration::from_millis(500));
        let (client, _) = client(dir.path());
        let other = client.clone();
        drop(client);
        std::thread::sleep(Duration::from_millis(800));
        assert!(read_file(dir.path()).is_some());
        drop(other);
        assert!(wait_for(|| read_file(dir.path()).is_none()));
        host.join().unwrap();
    }

    #[test]
    fn other_protocol_is_rejected_not_adopted() {
        let dir = tempfile::tempdir().unwrap();
        let host = start_host(dir.path(), Duration::from_secs(60));
        let file = read_file(dir.path()).unwrap();
        let mut s = TcpStream::connect(("127.0.0.1", file.port)).unwrap();
        let hello = serde_json::to_string(&Envelope {
            rid: 0,
            req: Request::Hello {
                token: file.token.clone(),
                protocol: 999,
            },
        })
        .unwrap();
        s.write_all(format!("{hello}\n").as_bytes()).unwrap();
        let mut reply = String::new();
        BufReader::new(s).read_line(&mut reply).unwrap();
        assert!(matches!(
            serde_json::from_str::<Msg>(&reply).unwrap(),
            Msg::Reject { .. }
        ));
        let (c, _) = client(dir.path());
        c.shutdown().unwrap();
        host.join().unwrap();
    }
}

/// Not process based, so it also runs on Windows: an attached launcher must stay connected through
/// quiet periods (a leftover read timeout once dropped the connection after 5 s).
#[cfg(test)]
mod quiet_tests {
    use super::*;

    struct Ignore;
    impl Sink for Ignore {
        fn output(&self, _id: &str, _data: &str) {}
        fn state(&self, _ev: &StateEvent) {}
    }

    #[test]
    fn connection_survives_quiet_periods() {
        let dir = tempfile::tempdir().unwrap();
        let opts = HostOptions {
            dir: dir.path().to_path_buf(),
            sha: "test".into(),
            idle_exit: Duration::from_secs(60),
        };
        let host = std::thread::spawn(move || run_host(opts).unwrap());
        let end = Instant::now() + Duration::from_secs(10);
        while read_file(dir.path()).is_none() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(50));
        }
        let c = RemoteManager::attach(
            dir.path().to_path_buf(),
            PathBuf::from("unused"),
            "test".into(),
            Arc::new(Ignore),
        )
        .unwrap();
        std::thread::sleep(Duration::from_secs(7)); // longer than the handshake's 5 s timeout
        assert!(
            c.0.conn
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|c| c.alive.load(Ordering::SeqCst)),
            "connection was dropped"
        );
        c.call(Request::StopAll, Duration::from_secs(5))
            .expect("host still answers");
        c.shutdown().unwrap();
        host.join().unwrap();
    }
}
