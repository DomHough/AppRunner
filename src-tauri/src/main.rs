#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod update;

use runner_core::config;
use runner_core::docker::{self, DockerStatus};
use runner_core::git::{self, GitInfo};
use runner_core::host::{self, ConnectError, HostOptions, RemoteManager};
use runner_core::launch::{self, LaunchSpec};
use runner_core::model::{App, Config, Group, LaunchConfig, Profile, ReleaseChannel};
use runner_core::portmap::{self, Input as PortInput, Kind as PortKind, Row as PortRow};
use runner_core::ports;
use runner_core::process::{Manager, Runner, Sink, StateEvent};
use runner_core::profiles;
use runner_core::shell::{ShellManager, ShellSink};
use serde::Serialize;
use serde_json::json;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager as _, State};

struct TauriSink(AppHandle);

impl Sink for TauriSink {
    fn output(&self, _id: &str, _data: &str) {}
    fn error(&self, message: &str) {
        let _ = self.0.emit("runner-error", message);
    }
    fn state(&self, ev: &StateEvent) {
        let _ = self.0.emit("app-state", ev);
    }
}

struct TauriShellSink(AppHandle);

impl ShellSink for TauriShellSink {
    fn output(&self, id: &str, data: &str) {
        let _ = self
            .0
            .emit("shell-output", json!({ "id": id, "data": data }));
    }
    fn exit(&self, id: &str) {
        let _ = self.0.emit("shell-exit", json!({ "id": id }));
    }
}

struct Ctx {
    manager: Arc<dyn Runner>,
    /// Set when apps run in the background host (they then outlive the launcher).
    remote: Option<RemoteManager>,
    /// Why the background host could not be used this session, if it was wanted.
    host_notice: Mutex<Option<String>>,
    stale_host: Mutex<Option<host::HostFile>>,
    ports_cache: Arc<Mutex<Option<PortCache>>>,
    shells: ShellManager,
    config: Mutex<Config>,
    config_error: Option<String>,
    dir: PathBuf,
    profiles: Vec<Profile>,
}

type Res<T> = Result<T, String>;

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

impl Ctx {
    fn commit(&self, live: &mut Config, next: Config) -> Res<()> {
        if let Some(error) = &self.config_error {
            return Err(error.clone());
        }
        config::save(&self.dir, &next).map_err(err)?;
        *live = next;
        *self.ports_cache.lock().unwrap() = None;
        Ok(())
    }

    /// Launch spec for a configuration id (looked up across all apps).
    fn spec_for(&self, id: &str) -> Res<LaunchSpec> {
        if self.stale_host.lock().unwrap().is_some() {
            return Err("Terminate the incompatible host before launching".into());
        }
        let cfg = self.config.lock().unwrap().clone();
        let (app, lc) = find_config(&cfg, id).ok_or("unknown launch configuration")?;
        let profile = self
            .profiles
            .iter()
            .find(|p| p.id == lc.profile_id)
            .ok_or("unknown profile")?;
        let mut spec = launch::build(app, lc, profile, cfg!(windows)).map_err(err)?;
        for (key, value) in &mut spec.env {
            if value == SECRET_REFERENCE {
                *value = secret_entry(id, key)?
                    .get_password()
                    .map_err(|e| format!("Cannot read saved secret {key}. {e}"))?;
            }
        }
        // Sent with the spec so a background host started with a shorter PATH uses it too.
        if cfg!(unix) {
            spec.env
                .entry("PATH".into())
                .or_insert_with(runner_core::login_path::path);
        }
        Ok(spec)
    }
}

const SECRET_REFERENCE: &str = "keyring://app-runner";
fn secret_entry(id: &str, key: &str) -> Res<keyring::Entry> {
    keyring::Entry::new("dev.apprunner.app", &format!("{id}/{key}")).map_err(err)
}

#[tauri::command(async)]
fn store_secret(ctx: State<Ctx>, id: String, key: String, value: String) -> Res<()> {
    if find_config(&ctx.config.lock().unwrap(), &id).is_none() {
        return Err("Unknown configuration".into());
    }
    if key.is_empty() || key.contains(['=', '/', '\0']) || value.is_empty() {
        return Err("Enter a valid variable name and value".into());
    }
    secret_entry(&id, &key)?.set_password(&value).map_err(err)
}

fn find_config<'a>(cfg: &'a Config, id: &str) -> Option<(&'a App, &'a LaunchConfig)> {
    cfg.apps
        .iter()
        .find_map(|a| a.configs.iter().find(|c| c.id == id).map(|c| (a, c)))
}

fn new_id(prefix: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{prefix}-{nanos:x}{:x}", N.fetch_add(1, Ordering::Relaxed))
}

fn folder_name(p: &std::path::Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "app".into())
}

fn new_config(name: String, folder: String, profile_id: String) -> LaunchConfig {
    LaunchConfig {
        id: new_id("cfg"),
        name,
        folder,
        profile_id,
        values: BTreeMap::new(),
        targets: BTreeMap::new(),
        extra_env: BTreeMap::new(),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    config_error: Option<String>,
    config: Config,
    profiles: Vec<Profile>,
    states: Vec<StateEvent>,
    /// Launch configuration id -> compose file (path relative to the app folder).
    compose: BTreeMap<String, String>,
}

#[tauri::command(async)]
fn get_state(ctx: State<Ctx>) -> Snapshot {
    snapshot(&ctx)
}

fn snapshot(ctx: &Ctx) -> Snapshot {
    // Lock once: a second `lock()` in the same expression deadlocks the UI thread.
    let config = ctx.config.lock().unwrap().clone();
    Snapshot {
        config_error: ctx.config_error.clone(),
        compose: compose_overview(&config.apps),
        config,
        profiles: ctx.profiles.clone(),
        states: ctx.manager.all_states(),
    }
}

fn compose_overview(apps: &[App]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for app in apps {
        let root = PathBuf::from(&app.path);
        for lc in &app.configs {
            if let Some(f) = docker::find_compose(&root, &lc.dir(&app.path)) {
                let rel = f
                    .strip_prefix(&root)
                    .unwrap_or(&f)
                    .to_string_lossy()
                    .replace('\\', "/");
                out.insert(lc.id.clone(), rel);
            }
        }
    }
    out
}

fn compose_file(ctx: &Ctx, id: &str, expected: &str) -> Res<PathBuf> {
    let cfg = ctx.config.lock().unwrap();
    let (app, lc) = find_config(&cfg, id).ok_or("unknown launch configuration")?;
    let root = PathBuf::from(&app.path);
    let path = docker::find_compose(&root, &lc.dir(&app.path)).ok_or("No compose file found")?;
    if path
        .strip_prefix(&root)
        .unwrap_or(&path)
        .to_string_lossy()
        .replace('\\', "/")
        != expected
    {
        return Err("Compose file changed. Refresh the configuration before continuing.".into());
    }
    Ok(path)
}

#[derive(Serialize)]
struct ComposeInfo {
    status: DockerStatus,
    running: Vec<String>,
    /// Every service of the file; just the running ones when it cannot be read.
    services: Vec<String>,
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Res<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(err)
}

#[tauri::command]
async fn docker_status() -> Res<DockerStatus> {
    blocking(docker::status).await
}

/// Launches Docker Desktop; the UI polls `docker_status` until it answers.
#[tauri::command]
async fn start_docker() -> Res<()> {
    blocking(docker::start_desktop).await?.map_err(err)
}

/// Check the published releases for this user's selected channel.
#[tauri::command]
async fn update_check(app: AppHandle, ctx: State<'_, Ctx>) -> Res<update::UpdateInfo> {
    let channel = ctx.config.lock().unwrap().release_channel;
    Ok(update::check(&app, channel).await)
}

#[tauri::command(async)]
fn set_release_channel(
    ctx: State<Ctx>,
    service: State<update::Service>,
    channel: ReleaseChannel,
) -> Res<()> {
    let mut cfg = ctx.config.lock().unwrap();
    if cfg.release_channel == channel {
        return Ok(());
    }
    service.clear()?;
    let mut changed = cfg.clone();
    changed.release_channel = channel;
    ctx.commit(&mut cfg, changed)
}

#[tauri::command]
async fn update_start(
    app: AppHandle,
    ctx: State<'_, Ctx>,
    service: State<'_, update::Service>,
    version: String,
) -> Res<()> {
    let channel = {
        let cfg = ctx.config.lock().unwrap();
        service.begin(&version)?;
        cfg.release_channel
    };
    service.download(&app, channel, &version).await
}

#[tauri::command(async)]
fn update_progress(service: State<update::Service>) -> update::Progress {
    service.progress()
}

/// Install the verified update and restart the launcher. The background host can survive the restart.
#[tauri::command]
async fn update_restart(app: AppHandle, keep_apps: bool, version: String) -> Res<()> {
    blocking(move || {
        let ctx = app.state::<Ctx>();
        if keep_apps
            && !keep_on_exit(
                ctx.config.lock().unwrap().background_host,
                ctx.remote.is_some(),
            )
        {
            return Err("Apps can only keep running when the background host is enabled".into());
        }
        app.state::<update::Service>().install(&version, || {
            ctx.shells.close_all();
            match (&ctx.remote, keep_apps) {
                (Some(_), true) => Ok(()),
                (Some(r), false) => r.shutdown(),
                (None, _) => ctx.manager.stop_all(),
            }
            .map_err(err)
        })?;
        app.restart();
    })
    .await?
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HostInfo {
    /// The saved setting (takes effect on the next launch).
    enabled: bool,
    /// This session's apps run in the background host.
    active: bool,
    notice: Option<String>,
    stale: bool,
}

#[tauri::command(async)]
fn host_info(ctx: State<Ctx>) -> HostInfo {
    let stale = ctx.stale_host.lock().unwrap().is_some();
    HostInfo {
        enabled: ctx.config.lock().unwrap().background_host,
        active: ctx.remote.is_some(),
        notice: ctx.host_notice.lock().unwrap().clone(),
        stale,
    }
}

#[tauri::command(async)]
fn set_background_host(ctx: State<Ctx>, enabled: bool) -> Res<()> {
    let mut live = ctx.config.lock().unwrap();
    let mut cfg = live.clone();
    cfg.background_host = enabled;
    ctx.commit(&mut live, cfg)
}

/// Kills a background host of another version, and with it the apps it runs.
#[tauri::command(async)]
fn host_kill_stale(ctx: State<Ctx>) -> Res<()> {
    let mut slot = ctx.stale_host.lock().unwrap();
    let file = slot.as_ref().ok_or("No incompatible host")?;
    host::retire_legacy(&ctx.dir, file).map_err(err)?;
    *slot = None;
    *ctx.host_notice.lock().unwrap() = None;
    Ok(())
}

/// The host runs a copy of this executable, so installing an update over the launcher never hits a
/// locked file. Copies are named by build, which also keeps stale ones apart.
fn attach_host(dir: &std::path::Path, sink: Arc<dyn Sink>) -> Result<RemoteManager, ConnectError> {
    let other = |e: std::io::Error| ConnectError::Other(e.to_string());
    let sha: String = update::BUILD_SHA.chars().take(12).collect();
    let build = if sha.is_empty() { "dev" } else { &sha };
    let tag = format!("v{}-{build}", host::PROTOCOL);
    let hosts = dir.join("host");
    std::fs::create_dir_all(&hosts).map_err(other)?;
    let copy = hosts.join(format!(
        "app-runner-host-{tag}{}",
        std::env::consts::EXE_SUFFIX
    ));
    let me = std::env::current_exe().map_err(other)?;
    let same = std::fs::metadata(&copy)
        .ok()
        .zip(std::fs::metadata(&me).ok())
        .is_some_and(|(a, b)| a.len() == b.len() && a.modified().ok() >= b.modified().ok());
    // A copy in use by a running host of this build cannot be replaced, and need not be.
    if !same {
        // Never truncate an executable that might currently be running.
        let pending = hosts.join(new_id("pending"));
        let result = std::fs::copy(&me, &pending).and_then(|_| std::fs::rename(&pending, &copy));
        if let Err(e) = result {
            let _ = std::fs::remove_file(&pending);
            if !copy.exists() {
                return Err(other(e));
            }
        }
    }
    let attached = RemoteManager::attach(dir.to_path_buf(), copy.clone(), tag, sink);
    // Hosts of other builds that have since exited leave their copies behind.
    if let Ok(entries) = std::fs::read_dir(&hosts) {
        for e in entries.flatten().filter(|e| {
            e.path() != copy
                && e.file_name()
                    .to_string_lossy()
                    .starts_with("app-runner-host-")
        }) {
            let _ = std::fs::remove_file(e.path()); // fails while that host still runs
        }
    }
    attached
}

fn host_main(args: &[String]) {
    let arg = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let Some(dir) = arg("--dir") else { return };
    let opts = HostOptions {
        dir: dir.into(),
        sha: arg("--sha").unwrap_or_default(),
        idle_exit: std::time::Duration::from_secs(20),
    };
    let _ = host::run_host(opts);
}

/// Branch and upstream comparison for an app folder. Runs off the UI thread;
/// with `fetch` it contacts the remote first, but never for longer than 20 s.
#[tauri::command]
async fn git_status(ctx: State<'_, Ctx>, id: String, fetch: bool) -> Res<GitInfo> {
    let path = {
        let cfg = ctx.config.lock().unwrap();
        cfg.apps
            .iter()
            .find(|a| a.id == id)
            .map(|a| PathBuf::from(&a.path))
            .ok_or_else(|| "unknown app".to_string())?
    };
    blocking(move || git::status(&path, fetch, std::time::Duration::from_secs(20))).await
}

fn app_path(ctx: &Ctx, id: &str, require_stopped: bool) -> Res<PathBuf> {
    let cfg = ctx.config.lock().unwrap();
    let app = cfg
        .apps
        .iter()
        .find(|a| a.id == id)
        .ok_or_else(|| "unknown app".to_string())?;
    if require_stopped && app.configs.iter().any(|c| ctx.manager.is_active(&c.id)) {
        return Err("Stop this app's running configurations first; changing the code under a running app can break it.".into());
    }
    Ok(PathBuf::from(&app.path))
}

#[tauri::command]
async fn git_branches(ctx: State<'_, Ctx>, id: String) -> Res<git::Branches> {
    let path = app_path(&ctx, &id, false)?;
    blocking(move || git::branches(&path)).await
}

#[tauri::command]
async fn git_checkout(ctx: State<'_, Ctx>, id: String, branch: String) -> Res<()> {
    let path = app_path(&ctx, &id, true)?;
    blocking(move || git::checkout(&path, &branch)).await?
}

/// Fast-forward-only pull. Allowed while configs run: hot-reloading apps pick the changes up.
#[tauri::command]
async fn git_pull(ctx: State<'_, Ctx>, id: String) -> Res<String> {
    let path = app_path(&ctx, &id, false)?;
    let generated = ctx.config.lock().unwrap().generated_file_patterns.clone();
    blocking(move || git::pull_ff(&path, &generated)).await?
}

#[derive(Clone)]
struct PortCache {
    at: std::time::Instant,
    rows: Vec<PortInput>,
    sources: BTreeMap<PathBuf, BTreeMap<String, String>>,
}
fn declarations(cfg: &Config, profiles: &[Profile]) -> PortCache {
    let mut inputs = Vec::new();
    let mut sources = BTreeMap::new();
    for app in &cfg.apps {
        let root = PathBuf::from(&app.path);
        for lc in &app.configs {
            let dir = lc.dir(&app.path);
            let spec = profiles
                .iter()
                .find(|p| p.id == lc.profile_id)
                .and_then(|p| launch::build(app, lc, p, cfg!(windows)).ok());
            let found = spec
                .as_ref()
                .and_then(|s| portmap::declared(&s.env, &s.args, &dir));
            inputs.push(PortInput {
                id: lc.id.clone(),
                app: app.name.clone(),
                name: lc.name.clone(),
                kind: PortKind::App,
                port: found.as_ref().map(|f| f.0),
                source: found.map(|f| f.1),
                running: false,
                pid: None,
            });
            if let Some(file) = portmap::compose_for(&root, &dir) {
                if !sources.contains_key(&file) {
                    sources.insert(file.clone(), BTreeMap::new());
                    for (service, port) in portmap::compose_ports(&file) {
                        let id = format!("docker:{}:{service}:{port}", file.display());
                        sources
                            .get_mut(&file)
                            .unwrap()
                            .insert(id.clone(), service.clone());
                        inputs.push(PortInput {
                            id,
                            app: app.name.clone(),
                            name: service,
                            kind: PortKind::Docker,
                            port: Some(port),
                            source: file.file_name().map(|n| n.to_string_lossy().to_string()),
                            running: false,
                            pid: None,
                        });
                    }
                }
            }
        }
    }
    PortCache {
        at: std::time::Instant::now(),
        rows: inputs,
        sources,
    }
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PortOverview {
    rows: Vec<PortRow>,
    inventory_available: bool,
    docker_unknown: Vec<String>,
}

#[tauri::command]
async fn ports_overview(
    ctx: State<'_, Ctx>,
    refresh: bool,
    docker_running: bool,
) -> Res<PortOverview> {
    let cache = ctx.ports_cache.clone();
    let manager = ctx.manager.clone();
    let cfg = ctx.config.lock().unwrap().clone();
    let profiles = ctx.profiles.clone();
    blocking(move || {
        let mut data = {
            let mut entry = cache.lock().unwrap();
            if refresh || entry.as_ref().is_none_or(|c| c.at.elapsed().as_secs() > 30) {
                *entry = Some(declarations(&cfg, &profiles));
            }
            entry.as_ref().unwrap().clone()
        };
        let mut docker_unknown = Vec::new();
        for (file, ids) in data.sources {
            let services = if docker_running {
                docker::running_services(&file).ok()
            } else {
                None
            };
            for r in data.rows.iter_mut().filter(|r| ids.contains_key(&r.id)) {
                if let Some(names) = &services {
                    r.running = names.contains(&ids[&r.id]);
                } else {
                    docker_unknown.push(r.id.clone())
                }
            }
        }
        for r in data.rows.iter_mut().filter(|r| r.kind == PortKind::App) {
            r.running = manager.is_active(&r.id);
            r.pid = manager.pid(&r.id);
        }
        let listeners = if data.rows.is_empty() {
            vec![]
        } else {
            portmap::listeners()
        };
        let procs = if listeners.is_empty() {
            Default::default()
        } else {
            portmap::processes()
        };
        let inventory_available = !listeners.is_empty() && !procs.is_empty();
        let rows = if inventory_available {
            portmap::analyze(data.rows, &listeners, &procs)
        } else {
            portmap::analyze(data.rows, &[], &procs)
        };
        PortOverview {
            rows,
            inventory_available,
            docker_unknown,
        }
    })
    .await
}
#[tauri::command]
async fn compose_info(ctx: State<'_, Ctx>, id: String, expected: String) -> Res<ComposeInfo> {
    let file = compose_file(&ctx, &id, &expected)?;
    blocking(move || {
        let running = docker::running_services(&file)?;
        let mut services = docker::services(&file).unwrap_or_default();
        for name in &running {
            if !services.contains(name) {
                services.push(name.clone());
            }
        }
        Ok::<_, anyhow::Error>(ComposeInfo {
            status: DockerStatus::Running,
            running,
            services,
        })
    })
    .await?
    .map_err(err)
}

#[tauri::command]
async fn compose_up(ctx: State<'_, Ctx>, id: String, expected: String) -> Res<String> {
    let file = compose_file(&ctx, &id, &expected)?;
    blocking(move || docker::up(&file)).await?.map_err(err)
}

#[tauri::command]
async fn compose_stop(ctx: State<'_, Ctx>, id: String, expected: String) -> Res<String> {
    let file = compose_file(&ctx, &id, &expected)?;
    blocking(move || docker::stop(&file)).await?.map_err(err)
}

/// Registers a project folder as one app, with a launch configuration for
/// every Spring Boot / TanStack Start project found in it (or its sub-folders),
/// or a single custom command when none is found.
#[tauri::command(async)]
fn add_app(ctx: State<Ctx>, path: String) -> Res<App> {
    let dir = PathBuf::from(&path);
    let found = profiles::discover(&dir, &ctx.profiles);
    let name_of = |pid: &str| {
        ctx.profiles
            .iter()
            .find(|p| p.id == pid)
            .map(|p| p.name.clone())
            .unwrap_or_default()
    };
    let configs: Vec<LaunchConfig> = found
        .iter()
        .map(|f| {
            let shared = found
                .iter()
                .filter(|o| o.profile_id == f.profile_id)
                .count()
                > 1;
            let name = if shared && !f.folder.is_empty() {
                f.folder.clone()
            } else {
                name_of(&f.profile_id)
            };
            new_config(name, f.folder.clone(), f.profile_id.clone())
        })
        .collect();
    // Nothing recognised: start with an empty custom command (Python module when it looks like a Python project).
    let configs = if configs.is_empty() {
        let mut lc = new_config(
            "Custom command".into(),
            String::new(),
            profiles::CUSTOM.into(),
        );
        let python = ["pyproject.toml", "requirements.txt", "setup.py"]
            .iter()
            .any(|f| dir.join(f).exists());
        lc.values.insert(
            "kind".into(),
            serde_json::json!(if python { "python-module" } else { "command" }),
        );
        vec![lc]
    } else {
        configs
    };
    let app = App {
        id: new_id("app"),
        name: folder_name(&dir),
        path,
        configs,
        wait_for_ready: true,
    };
    let mut live = ctx.config.lock().unwrap();
    let mut cfg = live.clone();
    cfg.apps.push(app.clone());
    ctx.commit(&mut live, cfg)?;
    Ok(app)
}

/// Adds a launch configuration to an app. `folder` is relative to the app
/// folder (or absolute); the profile is detected unless given.
#[tauri::command(async)]
fn add_config(
    ctx: State<Ctx>,
    app_id: String,
    folder: String,
    profile_id: Option<String>,
) -> Res<LaunchConfig> {
    let mut live = ctx.config.lock().unwrap();
    let mut cfg = live.clone();
    let app = cfg
        .apps
        .iter_mut()
        .find(|a| a.id == app_id)
        .ok_or("unknown app")?;
    let dir = LaunchConfig {
        folder: folder.clone(),
        ..new_config(String::new(), String::new(), String::new())
    }
    .dir(&app.path);
    let profile = match profile_id {
        Some(id) => ctx.profiles.iter().find(|p| p.id == id),
        None => profiles::detect(&dir, &ctx.profiles),
    }
    .ok_or("Couldn't recognise that folder. Choose a type (e.g. Custom command) instead of auto-detect.")?;
    let label = if folder.trim().is_empty() {
        profile.name.clone()
    } else {
        folder_name(std::path::Path::new(folder.trim()))
    };
    let name = if app.configs.iter().any(|c| c.name == label) {
        format!("{label} {}", app.configs.len() + 1)
    } else {
        label
    };
    let lc = new_config(name, folder, profile.id.clone());
    app.configs.push(lc.clone());
    ctx.commit(&mut live, cfg)?;
    Ok(lc)
}

#[tauri::command(async)]
fn save_app(ctx: State<Ctx>, app: App) -> Res<BTreeMap<String, String>> {
    let mut live = ctx.config.lock().unwrap();
    let mut cfg = live.clone();
    let slot = cfg
        .apps
        .iter_mut()
        .find(|a| a.id == app.id)
        .ok_or("unknown app")?;
    // Edits only: configs are added/removed through their own commands, so a
    // late auto-save of a stale draft can't resurrect or drop one.
    slot.name = app.name;
    slot.wait_for_ready = app.wait_for_ready;
    for c in &mut slot.configs {
        if let Some(edited) = app.configs.iter().find(|e| e.id == c.id) {
            *c = edited.clone();
        }
    }
    let compose = compose_overview(std::slice::from_ref(slot));
    ctx.commit(&mut live, cfg)?;
    Ok(compose)
}

fn prune_groups(cfg: &mut Config, removed: &[String]) {
    for g in &mut cfg.groups {
        g.config_ids.retain(|c| !removed.contains(c));
    }
}

#[tauri::command(async)]
fn remove_config(ctx: State<Ctx>, app_id: String, config_id: String) -> Res<()> {
    ctx.manager.forget(&config_id).map_err(err)?;
    let mut live = ctx.config.lock().unwrap();
    let mut cfg = live.clone();
    if let Some(app) = cfg.apps.iter_mut().find(|a| a.id == app_id) {
        app.configs.retain(|c| c.id != config_id);
    }
    prune_groups(&mut cfg, &[config_id]);
    ctx.commit(&mut live, cfg)
}

#[tauri::command(async)]
fn remove_app(ctx: State<Ctx>, id: String) -> Res<()> {
    let mut live = ctx.config.lock().unwrap();
    let mut cfg = live.clone();
    let ids: Vec<String> = cfg
        .apps
        .iter()
        .find(|a| a.id == id)
        .map(|a| a.configs.iter().map(|c| c.id.clone()).collect())
        .unwrap_or_default();
    for c in &ids {
        ctx.manager.forget(c).map_err(err)?;
    }
    cfg.apps.retain(|a| a.id != id);
    prune_groups(&mut cfg, &ids);
    ctx.commit(&mut live, cfg)
}

#[tauri::command(async)]
fn save_group(ctx: State<Ctx>, group: Group) -> Res<()> {
    let mut live = ctx.config.lock().unwrap();
    let mut cfg = live.clone();
    match cfg.groups.iter_mut().find(|g| g.id == group.id) {
        Some(slot) => *slot = group,
        None => cfg.groups.push(group),
    }
    ctx.commit(&mut live, cfg)
}

#[tauri::command(async)]
fn remove_group(ctx: State<Ctx>, id: String) -> Res<()> {
    let mut live = ctx.config.lock().unwrap();
    let mut cfg = live.clone();
    cfg.groups.retain(|g| g.id != id);
    ctx.commit(&mut live, cfg)
}

#[tauri::command(async)]
fn config_options(
    ctx: State<Ctx>,
    id: String,
    folder: String,
) -> Res<BTreeMap<String, Vec<String>>> {
    let cfg = ctx.config.lock().unwrap();
    let (app, lc) = find_config(&cfg, &id).ok_or("unknown launch configuration")?;
    let profile = ctx
        .profiles
        .iter()
        .find(|p| p.id == lc.profile_id)
        .ok_or("unknown profile")?;
    let mut draft = lc.clone();
    draft.folder = folder;
    let path = draft.dir(&app.path);
    drop(cfg);
    Ok(profiles::resolve_options(profile, &path))
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct CommandPreview {
    custom_env: Vec<String>,
    command: String,
    windows: bool,
    program: String,
    args: Vec<String>,
    cwd: String,
    env: BTreeMap<String, String>,
}

/// The command a configuration would launch with, for the (possibly unsaved) edited values.
#[tauri::command(async)]
fn preview_command(ctx: State<Ctx>, app_path: String, config: LaunchConfig) -> Res<CommandPreview> {
    let profile = ctx
        .profiles
        .iter()
        .find(|p| p.id == config.profile_id)
        .ok_or("unknown profile")?;
    let app = App {
        id: String::new(),
        name: String::new(),
        path: app_path,
        configs: vec![],
        wait_for_ready: true,
    };
    let spec = launch::build(&app, &config, profile, cfg!(windows)).map_err(err)?;
    Ok(CommandPreview {
        custom_env: config.extra_env.keys().cloned().collect(),
        windows: cfg!(windows),
        program: spec.program,
        args: spec.args,
        command: spec.display,
        cwd: spec.cwd,
        env: spec.env,
    })
}

#[tauri::command(async)]
fn port_is_free(port: u16) -> bool {
    ports::is_free(port)
}

#[tauri::command(async)]
fn free_port(start: u16) -> Option<u16> {
    ports::find_free(start)
}

#[tauri::command(async)]
fn start_config(ctx: State<Ctx>, id: String) -> Res<()> {
    let spec = ctx.spec_for(&id)?;
    ctx.manager.start(&spec).map_err(err)
}

#[tauri::command(async)]
fn stop_config(ctx: State<Ctx>, id: String) -> Res<()> {
    ctx.manager.stop(&id).map_err(err)
}

#[tauri::command]
async fn restart_config(ctx: State<'_, Ctx>, id: String) -> Res<()> {
    let spec = ctx.spec_for(&id)?;
    let manager = ctx.manager.clone();
    // restart blocks while the old process exits, so keep it off the UI thread
    tauri::async_runtime::spawn_blocking(move || manager.restart(&spec))
        .await
        .map_err(err)?
        .map_err(err)
}

#[tauri::command(async)]
fn start_app(ctx: State<Ctx>, id: String) -> Res<()> {
    let app = ctx
        .config
        .lock()
        .unwrap()
        .apps
        .iter()
        .find(|a| a.id == id)
        .cloned()
        .ok_or("unknown app")?;
    start_ids(
        &ctx,
        app.configs.iter().map(|c| c.id.clone()).collect(),
        app.wait_for_ready,
    )
}

#[tauri::command(async)]
fn stop_app(ctx: State<Ctx>, id: String) -> Res<()> {
    let app = ctx
        .config
        .lock()
        .unwrap()
        .apps
        .iter()
        .find(|a| a.id == id)
        .cloned()
        .ok_or("unknown app")?;
    for c in app.configs.iter().rev() {
        ctx.manager.stop(&c.id).map_err(err)?;
    }
    Ok(())
}

fn start_ids(ctx: &Ctx, ids: Vec<String>, wait_for_ready: bool) -> Res<()> {
    let specs = ids
        .iter()
        .filter(|c| !ctx.manager.is_active(c))
        .map(|c| ctx.spec_for(c))
        .collect::<Res<Vec<_>>>()?;
    ctx.manager.start_many(specs, wait_for_ready).map_err(err)
}

#[tauri::command(async)]
fn start_group(ctx: State<Ctx>, id: String) -> Res<()> {
    let group = ctx
        .config
        .lock()
        .unwrap()
        .groups
        .iter()
        .find(|g| g.id == id)
        .cloned()
        .ok_or("unknown group")?;
    start_ids(&ctx, group.config_ids, group.wait_for_ready)
}

#[tauri::command(async)]
fn stop_group(ctx: State<Ctx>, id: String) -> Res<()> {
    let group = ctx
        .config
        .lock()
        .unwrap()
        .groups
        .iter()
        .find(|g| g.id == id)
        .cloned()
        .ok_or("unknown group")?;
    for a in group.config_ids.iter().rev() {
        ctx.manager.stop(a).map_err(err)?;
    }
    Ok(())
}

#[tauri::command]
async fn read_log(
    ctx: State<'_, Ctx>,
    id: String,
    cursor: String,
) -> Res<runner_core::process::LogPage> {
    let manager = ctx.manager.clone();
    blocking(move || manager.read_log(&id, &cursor))
        .await?
        .map_err(err)
}
#[tauri::command(async)]
fn clear_log(ctx: State<Ctx>, id: String) -> Res<()> {
    ctx.manager.clear_log(&id).map_err(err)
}

fn keep_on_exit(enabled: bool, attached: bool) -> bool {
    enabled && attached
}

#[tauri::command]
async fn close_launcher(app: AppHandle) -> Res<()> {
    blocking(move || {
        let ctx = app.state::<Ctx>();
        let keep = ctx.config.lock().unwrap().background_host;
        ctx.shells.close_all();
        if !keep_on_exit(keep, ctx.remote.is_some()) {
            ctx.manager.shutdown().map_err(err)?;
        }
        app.exit(0);
        Ok(())
    })
    .await?
}

/// Opens a one-off terminal in an app's folder (or in a launch configuration's
/// working subfolder). Nothing about it is saved.
#[tauri::command(async)]
fn open_shell(
    ctx: State<Ctx>,
    app_id: String,
    config_id: Option<String>,
    rows: u16,
    cols: u16,
) -> Res<String> {
    let dir = {
        let cfg = ctx.config.lock().unwrap();
        let app = cfg
            .apps
            .iter()
            .find(|a| a.id == app_id)
            .ok_or("unknown app")?;
        match config_id.and_then(|id| app.configs.iter().find(|c| c.id == id)) {
            Some(lc) => lc.dir(&app.path),
            None => PathBuf::from(&app.path),
        }
    };
    let id = new_id("sh");
    ctx.shells
        .open(&id, &dir, rows.max(2), cols.max(2))
        .map_err(err)?;
    Ok(id)
}

#[tauri::command(async)]
fn write_shell(ctx: State<Ctx>, id: String, data: String) -> Res<()> {
    ctx.shells.write(&id, &data).map_err(err)
}

#[tauri::command(async)]
fn resize_shell(ctx: State<Ctx>, id: String, rows: u16, cols: u16) {
    ctx.shells.resize(&id, rows.max(2), cols.max(2));
}

#[tauri::command(async)]
fn close_shell(ctx: State<Ctx>, id: String) {
    ctx.shells.close(&id);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--host") {
        return host_main(&args);
    }
    runner_core::login_path::prefetch();
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(update::Service::default())
        .setup(|app| {
            let dir = app.path().app_config_dir()?;
            let (config, config_error) = match config::load(&dir) {
                Ok(config) => (config, None),
                Err(e) => (Config::default(), Some(format!("Could not open {}. {e}. Fix the file and reopen AppRunner. Changes are disabled.", config::config_path(&dir).display()))),
            };
            let sink = Arc::new(TauriSink(app.handle().clone()));
            let (mut remote, mut host_notice, mut stale_host) = (None, None, None);
            if config_error.is_none() && (config.background_host || host::read_file(&dir).is_some()) {
                match attach_host(&dir, sink.clone()) {
                    Ok(r) => remote = Some(r),
                    Err(ConnectError::Incompatible { sha, reason, file }) => {
                        stale_host = Some(file);
                        host_notice = Some(format!(
                            "A background host from another version ({}) is still running apps and cannot be reattached: {reason}. Terminate it to continue; its apps will be stopped.",
                            sha.chars().take(7).collect::<String>()
                        ));
                    }
                    Err(e) => host_notice = Some(format!("Could not use the background host: {e}. Apps will stop when the launcher closes.")),
                }
            }
            let manager: Arc<dyn Runner> = match &remote {
                Some(r) => Arc::new(r.clone()),
                None => Arc::new(Manager::new(sink)),
            };
            let ctx = Ctx {
                manager,
                remote,
                host_notice: Mutex::new(host_notice),
                stale_host: Mutex::new(stale_host),
                ports_cache: Default::default(),
                shells: ShellManager::new(Arc::new(TauriShellSink(app.handle().clone()))),
                config: Mutex::new(config),
                config_error,
                dir,
                profiles: profiles::builtin(),
            };
            app.manage(ctx);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_state, add_app, add_config, save_app, remove_app, remove_config, save_group, remove_group,
            config_options, preview_command, port_is_free, free_port, start_config, stop_config, restart_config, start_app,
            stop_app, start_group, stop_group,
            read_log, clear_log, store_secret, close_launcher, ports_overview, docker_status, start_docker, compose_info, compose_up, compose_stop,
            git_status, git_branches, git_checkout, git_pull,
            update_check, set_release_channel, update_start, update_progress, update_restart, host_info, set_background_host, host_kill_stale,
            open_shell, write_shell, resize_shell, close_shell
        ])
        .build(tauri::generate_context!())
        .expect("error while building AppRunner")
        .run(|app, event| {
            // Route native Quit through the same draft flush and process cleanup
            // as closing the window. Programmatic exit/restart has an exit code.
            if let tauri::RunEvent::ExitRequested { api, code: None, .. } = event {
                if let Some(window) = app.get_webview_window("main") {
                    if window.close().is_ok() { api.prevent_exit(); }
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Ignore;
    impl Sink for Ignore {
        fn output(&self, _id: &str, _data: &str) {}
        fn state(&self, _ev: &StateEvent) {}
    }

    struct IgnoreShell;
    impl ShellSink for IgnoreShell {
        fn output(&self, _id: &str, _data: &str) {}
        fn exit(&self, _id: &str) {}
    }

    #[test]
    fn only_an_enabled_attached_host_can_keep_apps_across_exit_or_restart() {
        assert!(!keep_on_exit(false, false));
        assert!(!keep_on_exit(false, true));
        assert!(!keep_on_exit(true, false));
        assert!(keep_on_exit(true, true));
    }

    fn test_context() -> Ctx {
        Ctx {
            manager: Arc::new(Manager::new(Arc::new(Ignore))),
            remote: None,
            host_notice: Default::default(),
            stale_host: Default::default(),
            ports_cache: Default::default(),
            shells: ShellManager::new(Arc::new(IgnoreShell)),
            config: Mutex::new(Config::default()),
            config_error: None,
            dir: PathBuf::new(),
            profiles: profiles::builtin(),
        }
    }

    #[test]
    fn failed_commit_does_not_change_live_settings() {
        let mut ctx = test_context();
        ctx.dir = std::env::current_exe().unwrap(); // a regular file cannot contain apps.json
        let mut live = ctx.config.lock().unwrap();
        let before = live.clone();
        let next = Config {
            background_host: !live.background_host,
            ..before.clone()
        };
        assert!(ctx.commit(&mut live, next.clone()).is_err());
        assert_eq!(*live, before);
        drop(live);
        ctx.config_error = Some("corrupt file".into());
        assert_eq!(
            ctx.commit(&mut ctx.config.lock().unwrap(), next),
            Err("corrupt file".into())
        );
    }

    /// The window stays blank and unresponsive if this never returns.
    #[test]
    fn snapshot_returns() {
        let (done, result) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let ctx = test_context();
            snapshot(&ctx);
            done.send(()).unwrap();
        });
        assert!(
            result
                .recv_timeout(std::time::Duration::from_secs(5))
                .is_ok(),
            "snapshot deadlocked"
        );
    }
}
