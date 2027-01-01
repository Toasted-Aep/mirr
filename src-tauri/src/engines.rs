//! Sidecar engine supervisor.
//!
//! The Apple protocol engines are mature native programs that we run as separate,
//! supervised child processes rather than linking in-process. This keeps a clean
//! licensing boundary (UxPlay/GStreamer are GPL) and isolates crashes.
//!
//!   * AirPlay screen + audio RECEIVE  -> UxPlay (GStreamer)         `engines/uxplay.exe`
//!   * AirPlay 2 audio RECEIVE         -> shairport-sync (bundled)   `engines/shairport.exe`  [stretch]
//!   * AirCast (PC -> speakers) SEND   -> pyatv helper               `engines/aircast.exe`
//!
//! UxPlay is resolved from the bundled `engines/` resource dir first, then from
//! the standard winget install (`leapbtw.uxplay`), whose version 2 is a tray app
//! that `uxplay` knows how to start. It is spawned with a hidden
//! console (CREATE_NO_WINDOW) inside a kill-on-close Job Object (no orphans if
//! Mirr dies), its output is parsed for connection state, and its video window
//! is docked into the main UI by `embed`.

use std::collections::VecDeque;
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::json;
use tauri::{AppHandle, Emitter, Manager};

/// Install location of version 1 of the winget UxPlay package (`leapbtw.uxplay`).
fn uxplay_install() -> PathBuf {
    std::env::var_os("ProgramFiles(x86)")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)"))
        .join("uxplay-windows")
        .join("_internal")
}

fn default_receiver_mode() -> String {
    "dual".to_string()
}

fn default_true() -> bool {
    true
}

fn default_iphone_volume_step() -> u32 {
    5
}

fn default_bg_theme() -> String {
    "horizon".to_string()
}

fn default_close_action() -> String {
    "tray".to_string()
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineConfig {
    pub broadcast_name: String,
    pub fps: u32,
    #[serde(default = "default_true")]
    pub vsync: bool,
    pub always_on_top_mirror: bool,
    pub auto_theater: bool,
    pub audio_output_device: String,
    pub auto_switch_audio_output: bool,
    /// Not used any more: it sent music to a Dolby output that Windows didn't
    /// use. Kept so that settings files stay the same.
    #[serde(default = "default_true")]
    pub prefer_dolby_atmos: bool,
    #[serde(default = "default_true")]
    pub show_transport_controls: bool,
    #[serde(default = "default_receiver_mode")]
    pub receiver_mode: String,
    #[serde(default = "default_iphone_volume_step")]
    pub iphone_volume_step: u32,
    #[serde(default = "default_bg_theme")]
    pub bg_theme: String,
    #[serde(default = "default_close_action")]
    pub close_action: String,
}

impl EngineConfig {
    /// UI preset key corresponding to current fps and vsync settings.
    /// Aligned with frontend app.js runtimeSettings ("60-sync", "60-low", "30-eco").
    pub fn preset_name(&self) -> &'static str {
        compute_preset(self.fps, self.vsync)
    }
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            broadcast_name: "Mirr".to_string(),
            fps: 60,
            vsync: true,
            always_on_top_mirror: false,
            auto_theater: false,
            audio_output_device: "default".to_string(),
            auto_switch_audio_output: true,
            prefer_dolby_atmos: true,
            show_transport_controls: true,
            receiver_mode: "dual".to_string(),
            iphone_volume_step: 5,
            bg_theme: "horizon".to_string(),
            close_action: "tray".to_string(),
        }
    }
}

pub struct AirplayChild {
    pub child: Arc<Mutex<crate::uxplay::Engine>>,
    pub generation: u64,
    pub intentional_stop: Arc<AtomicBool>,
    pub supervisor: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct Supervised {
    airplay_rx: Option<AirplayChild>,
    airplay2_rx: Option<Child>,
    aircast: Option<Child>,
}

static STATE: Mutex<Supervised> = Mutex::new(Supervised {
    airplay_rx: None,
    airplay2_rx: None,
    aircast: None,
});
static GENERATION: AtomicU64 = AtomicU64::new(0);
/// Last (state, detail) emitted — lets the frontend query the current state
/// after it attaches its listeners (early events would otherwise be lost).
static LAST_STATE: Mutex<(String, String)> = Mutex::new((String::new(), String::new()));
static CONFIG: once_cell::sync::Lazy<Mutex<EngineConfig>> = once_cell::sync::Lazy::new(|| {
    #[cfg(test)]
    {
        Mutex::new(EngineConfig::default())
    }
    #[cfg(not(test))]
    {
        Mutex::new(load_config_from_path(&settings_path()))
    }
});

pub fn settings_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("Mirr").join("settings.json")
}

pub fn load_config_from_path(path: &std::path::Path) -> EngineConfig {
    match std::fs::read_to_string(path) {
        Ok(raw) => match serde_json::from_str::<EngineConfig>(&raw) {
            Ok(cfg) => sanitize_config(cfg),
            Err(e) => {
                eprintln!("[settings] Failed to parse {}: {e}", path.display());
                EngineConfig::default()
            }
        },
        Err(_) => EngineConfig::default(),
    }
}

pub fn save_config_to_path(cfg: &EngineConfig, path: &std::path::Path) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| std::path::Path::new("."));
    std::fs::create_dir_all(parent)?;

    let serialized = serde_json::to_string_pretty(cfg)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;

    // Atomic persistence: write to a temporary file in the same directory,
    // sync file buffers to physical disk, and atomically rename over destination.
    let file_name = path
        .file_name()
        .map(|f| f.to_string_lossy())
        .unwrap_or_else(|| std::borrow::Cow::Borrowed("settings.json"));
    let tmp_path = parent.join(format!("{}.{}.tmp", file_name, uuid::Uuid::new_v4()));

    let write_and_sync = || -> std::io::Result<()> {
        let mut file = std::fs::File::create(&tmp_path)?;
        file.write_all(serialized.as_bytes())?;
        file.sync_all()?;
        Ok(())
    };

    if let Err(e) = write_and_sync() {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }

    let mut rename_res = std::fs::rename(&tmp_path, path);
    #[cfg(windows)]
    if rename_res.is_err() {
        // On Windows, transient file locks (e.g. antivirus scanning) can cause temporary sharing violations.
        // Retry with backoff before failing.
        for _ in 0..5 {
            std::thread::sleep(std::time::Duration::from_millis(10));
            rename_res = std::fs::rename(&tmp_path, path);
            if rename_res.is_ok() {
                break;
            }
        }
    }

    if let Err(e) = rename_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }

    Ok(())
}

pub fn save_config() {
    let cfg = get_config();
    #[cfg(not(test))]
    if let Err(e) = save_config_to_path(&cfg, &settings_path()) {
        eprintln!("[settings] Failed to save settings: {e}");
    }
    #[cfg(test)]
    let _ = cfg;
}

pub fn get_config() -> EngineConfig {
    CONFIG.lock().unwrap().clone()
}

/// Normalize target FPS: supported values are 30 (Eco) and 60 (standard/sync). Any other value defaults to 60.
pub fn normalize_fps(fps: u32) -> u32 {
    match fps {
        30 => 30,
        _ => 60,
    }
}

/// Sanitize broadcast name: trim whitespace, falling back to "Mirr" if empty.
pub fn sanitize_broadcast_name(name: &str) -> String {
    let trimmed = name.trim().to_string();
    if trimmed.is_empty() {
        "Mirr".to_string()
    } else {
        trimmed
    }
}

/// Compute UI preset identifier corresponding to fps and vsync settings:
/// - "30-eco": 30 fps
/// - "60-sync": 60 fps with VSync
/// - "60-low": 60 fps without VSync
pub fn compute_preset(fps: u32, vsync: bool) -> &'static str {
    if fps == 30 {
        "30-eco"
    } else if vsync {
        "60-sync"
    } else {
        "60-low"
    }
}

/// Sanitize audio output device: trim whitespace, defaulting to "default" if empty.
pub fn sanitize_audio_device(dev: &str) -> String {
    let trimmed = dev.trim();
    if trimmed.is_empty() {
        "default".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Sanitize iPhone volume button step percentage (`1..=50`, defaulting to `5` when `0`).
pub fn sanitize_iphone_volume_step(step: u32) -> u32 {
    if step == 0 {
        5
    } else {
        step.clamp(1, 50)
    }
}

/// Sanitize background theme identifier.
pub fn sanitize_bg_theme(theme: &str) -> String {
    match theme.trim() {
        "horizon" | "graphite" | "ink" | "espresso" | "grid" | "acrylic" | "aurora" => {
            theme.trim().to_string()
        }
        _ => "horizon".to_string(),
    }
}

/// Sanitize window close button behavior (`"tray"`, `"minimize"`, or `"quit"`).
pub fn sanitize_close_action(action: &str) -> String {
    match action.trim().to_ascii_lowercase().as_str() {
        "tray" | "minimize" | "quit" => action.trim().to_ascii_lowercase(),
        _ => "tray".to_string(),
    }
}

/// Normalize and validate all engine configuration fields before application.
pub fn sanitize_config(mut cfg: EngineConfig) -> EngineConfig {
    cfg.broadcast_name = sanitize_broadcast_name(&cfg.broadcast_name);
    cfg.fps = normalize_fps(cfg.fps);
    cfg.audio_output_device = sanitize_audio_device(&cfg.audio_output_device);
    cfg.iphone_volume_step = sanitize_iphone_volume_step(cfg.iphone_volume_step);
    cfg.bg_theme = sanitize_bg_theme(&cfg.bg_theme);
    cfg.close_action = sanitize_close_action(&cfg.close_action);
    cfg
}

pub fn set_config(cfg: EngineConfig) -> EngineConfig {
    let cfg = sanitize_config(cfg);
    *CONFIG.lock().unwrap() = cfg.clone();
    #[cfg(not(test))]
    if let Err(e) = save_config_to_path(&cfg, &settings_path()) {
        eprintln!("[settings] Failed to persist settings: {e}");
    }
    cfg
}

/// Kill-on-close Job Object shared by every engine child: if Mirr dies for any
/// reason (including a crash), the OS reaps the engines with it.
#[cfg(windows)]
pub(crate) mod job {
    use once_cell::sync::Lazy;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    struct Job(HANDLE);
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    static JOB: Lazy<Option<Job>> = Lazy::new(|| unsafe {
        let handle = CreateJobObjectW(None, None).ok()?;
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(
            handle,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const std::ffi::c_void,
            std::mem::size_of_val(&info) as u32,
        )
        .ok()?;
        Some(Job(handle))
    });

    pub fn assign(child: &impl std::os::windows::io::AsRawHandle) {
        if let Some(job) = JOB.as_ref() {
            unsafe {
                let _ = AssignProcessToJobObject(job.0, HANDLE(child.as_raw_handle() as _));
            }
        }
    }
}

fn engine_path(app: &AppHandle, exe: &str) -> anyhow::Result<PathBuf> {
    let dir = app
        .path()
        .resource_dir()
        .map_err(|e| anyhow::anyhow!("resource_dir: {e}"))?;
    Ok(dir.join("engines").join(exe))
}

/// Locate uxplay.exe plus the bin dir (DLLs) and GStreamer plugin dir it needs.
fn resolve_uxplay(app: &AppHandle) -> anyhow::Result<(PathBuf, PathBuf, Option<PathBuf>)> {
    // 1) bundled next to the app resources
    if let Ok(bundled) = engine_path(app, "uxplay.exe") {
        if bundled.is_file() {
            let bin = bundled.parent().unwrap().to_path_buf();
            let plugins = bin.join("gstreamer-1.0");
            return Ok((bundled, bin.clone(), plugins.is_dir().then_some(plugins)));
        }
    }
    // 2) winget install
    let base = uxplay_install();
    let exe = base.join("bin").join("uxplay.exe");
    if exe.is_file() {
        let bin = base.join("bin");
        let lib = base.join("lib").join("gstreamer-1.0");
        let plugins = if lib.is_dir() {
            Some(lib)
        } else {
            find_dir_named(&base, "gstreamer-1.0", 3)
        };
        return Ok((exe, bin, plugins));
    }
    // 3) PATH
    if let Ok(found) = which("uxplay.exe") {
        let bin = found.parent().unwrap().to_path_buf();
        return Ok((found, bin, None));
    }
    // 4) version 2, which winget installs today
    if let Some(app) = crate::uxplay::find_app() {
        let bin = app.parent().unwrap().to_path_buf();
        let lib = bin.join("lib").join("gstreamer-1.0");
        return Ok((app, bin, lib.is_dir().then_some(lib)));
    }
    Err(anyhow::anyhow!("UxPlay isn't installed"))
}

/// Directory holding every uxplay export file (-md/-ca/-dacp).
/// Pre-created before each spawn: uxplay exit(1)s if a path is unwritable.
pub fn nowplaying_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("Mirr")
        .join("nowplaying")
}
pub fn md_path() -> PathBuf {
    nowplaying_dir().join("metadata.txt")
}
pub fn ca_path() -> PathBuf {
    nowplaying_dir().join("coverart.img")
}
pub fn dacp_path() -> PathBuf {
    nowplaying_dir().join("dacp.txt")
}

/// uxplay only removes its export files on graceful exit and we kill() it —
/// stale tokens/art must be swept before every spawn and after every stop.
pub fn clean_export_files() {
    for p in [md_path(), ca_path(), dacp_path()] {
        let _ = std::fs::remove_file(p);
    }
}

fn which(exe: &str) -> anyhow::Result<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(exe);
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err(anyhow::anyhow!("{exe} not on PATH"))
}

fn find_dir_named(root: &std::path::Path, name: &str, depth: u32) -> Option<PathBuf> {
    if depth == 0 {
        return None;
    }
    let entries = std::fs::read_dir(root).ok()?;
    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n == name) {
                return Some(p);
            }
            subdirs.push(p);
        }
    }
    subdirs
        .iter()
        .find_map(|d| find_dir_named(d, name, depth - 1))
}

fn emit_status(app: &AppHandle, state: &str, detail: &str) {
    *LAST_STATE.lock().unwrap() = (state.to_string(), detail.to_string());
    if state == "starting" && RENEWING.load(Ordering::SeqCst) {
        return; // over in a moment, and the window needn't show it
    }
    let _ = app.emit("airplay://status", json!({ "state": state, "detail": detail }));
}

pub fn receiver_state() -> serde_json::Value {
    let (state, detail) = LAST_STATE.lock().unwrap().clone();
    json!({ "state": state, "detail": detail })
}

pub fn diagnostics(app: &AppHandle) -> serde_json::Value {
    let (state, detail) = LAST_STATE.lock().unwrap().clone();
    let cfg = get_config();
    let lan_ip = crate::network::main_address().map(|ip| ip.to_string());
    let (ux_found, ux_path, d3d11) = match resolve_uxplay(app) {
        Ok((exe, _, plugins)) => {
            let has_d3d11 = plugins
                .as_ref()
                .is_some_and(|p| p.join("libgstd3d11.dll").is_file());
            (true, exe.to_string_lossy().to_string(), has_d3d11)
        }
        Err(_) => (false, String::new(), false),
    };
    json!({
        "lanIp": lan_ip,
        "hostname": crate::localsend::device_alias(),
        "broadcastName": cfg.broadcast_name,
        "engineState": state,
        "engineDetail": detail,
        "uxplayFound": ux_found,
        "uxplayPath": ux_path,
        "d3d11": d3d11,
        "fps": cfg.fps,
        "vsync": cfg.vsync,
        "audioOutputDevice": cfg.audio_output_device,
        "autoSwitchAudioOutput": cfg.auto_switch_audio_output,
        "localsendPort": crate::localsend::active_port(),
        "localsend_port_53317": crate::localsend::port_collision_status(),
        "airplay2Running": crate::airplay2::is_running(),
    })
}

/// The programs that phones connect to, by the names the user knows.
pub fn programs_phones_reach(app: &AppHandle) -> Vec<(&'static str, PathBuf)> {
    let mirr = std::env::current_exe().ok().map(|exe| ("Mirr", exe));
    let uxplay = (get_config().receiver_mode != "airplay2")
        .then(|| resolve_uxplay(app).ok())
        .flatten()
        .map(|(exe, _, _)| ("UxPlay", exe));
    mirr.into_iter().chain(uxplay).collect()
}

pub fn is_airplay_receiver_running() -> bool {
    let st = STATE.lock().unwrap();
    if let Some(rx) = st.airplay_rx.as_ref() {
        if let Ok(child) = rx.child.lock() {
            if child.try_wait().ok().flatten().is_none() {
                return true;
            }
        }
    }
    false
}

pub fn restart_airplay_receiver(app: &AppHandle) -> anyhow::Result<()> {
    if is_airplay_receiver_running() {
        stop_airplay_receiver(app);
        start_airplay_receiver(app)?;
    }
    Ok(())
}

/// Start the AirPlay screen/audio receiver. Advertises this PC using the
/// configured broadcast name (default "Mirr").
/// Build the Command for UxPlay with all CLI arguments and pipeline plugins.
pub fn build_uxplay_cmd(
    exe: &std::path::Path,
    cfg: &EngineConfig,
    has_d3d11: bool,
    exports_ok: bool,
) -> Command {
    let mut cmd = Command::new(exe);
    let sanitized_name = sanitize_broadcast_name(&cfg.broadcast_name);
    let name = sanitized_name.as_str();
    let fps_str = cfg.fps.to_string();

    cmd.args([
        "-n", name,
        "-nh",       // no "@hostname" suffix
        "-p", "7100", // port 7100 for screen mirroring (coexists with AirPlay 2 on 7000)
        "-fps", &fps_str,
        "-nofreeze", // don't leave a frozen last frame after a connection reset
        "-d", "1",   // log SET_PARAMETER volume updates
        // Nearly no volume of its own: the phone's volume becomes the Windows
        // volume. What the phone starts at, `-vol`, is added at each start.
        "-db", "-0.1:0.0",
    ]);

    // Show every picture as it arrives. With `-vsync`, UxPlay (1.72 and 1.73.6)
    // adds the clock difference twice when the first picture is older than its
    // pipeline: that picture is then due in some 57 years, and the screen stays
    // on it. It happened on 3 of 5 connections, so `cfg.vsync` isn't passed on.
    cmd.args(["-vsync", "no"]);

    // Audio output sink / device selection
    let audio_dev = sanitize_audio_device(&cfg.audio_output_device);
    if audio_dev != "default" {
        cmd.args(["-as", &format!("wasapisink device=\"{}\"", audio_dev)]);
    } else {
        cmd.args(["-as", "wasapisink"]);
    }

    if exports_ok {
        cmd.arg("-md").arg(md_path());
        cmd.arg("-ca").arg(ca_path()); // explicit filename — bare -ca renders in-window on the patched 1.72
        cmd.arg("-dacp").arg(dacp_path()); // explicit filename — bare -dacp is broken on Windows ($HOME unset)
    }

    // Hardware-accelerated decode and display pipeline.
    // Video converter override is omitted: UxPlay hardcodes CPU videoscale after
    // the converter, so GPU memory converters force readbacks and fail to link
    // with jpegdec. GStreamer autoplugger handles negotiation cleanly.
    if has_d3d11 {
        cmd.args([
            "-vd", "d3d11h264dec",
            "-vs", "d3d11videosink",
        ]);
    }

    cmd
}

/// The same start for UxPlay 2: its options go into a file, and the few that
/// can't stand there become settings of its GStreamer.
fn app_command(cmd: &Command, cfg: &EngineConfig) -> std::io::Result<Command> {
    if !crate::uxplay::profile_can_move(std::env::var_os("USERPROFILE"), std::env::var_os("APPDATA")) {
        return Err(std::io::Error::other(
            "this PC keeps its AppData folder somewhere else, which only UxPlay 1.72 can deal with",
        ));
    }
    let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
    let output = sanitize_audio_device(&cfg.audio_output_device);
    let there = crate::audio::list_devices().iter().any(|d| d.id == output);
    let home = nowplaying_dir().with_file_name("uxplay-2");
    crate::uxplay::write_options(&home, &crate::uxplay::options_line(&args, there))?;

    let mut app = Command::new(cmd.get_program());
    for (key, value) in cmd.get_envs() {
        if let Some(value) = value {
            app.env(key, value);
        }
    }
    app.current_dir(nowplaying_dir())
        .env("USERPROFILE", crate::uxplay::plain_path(&home))
        .env("GST_PLUGIN_FEATURE_RANK", "d3d11videosink:MAX");
    Ok(app)
}

/// The engine runs with a hidden console; its video output is docked into the
/// main window by `embed::ensure_watcher`.
pub fn start_airplay_receiver(app: &AppHandle) -> anyhow::Result<()> {
    // 1. Release STATE.lock() before path resolution and process spawn (Feature 1)
    {
        let mut st = STATE.lock().unwrap();
        if let Some(rx) = st.airplay_rx.as_mut() {
            if let Ok(child) = rx.child.lock() {
                if child.try_wait()?.is_none() {
                    return Ok(()); // already running
                }
            }
            st.airplay_rx = None; // reap a dead child, then restart
        }
    }

    // 2. Perform file scanning and path resolution without holding STATE.lock()
    let (exe, bin, plugins) = match resolve_uxplay(app) {
        Ok(res) => res,
        Err(e) => {
            let msg = e.to_string();
            emit_status(app, "missing", &msg);
            let _ = app.emit("error", serde_json::json!({ "engine": "airplay", "message": &msg }));
            return Err(e);
        }
    };
    let cfg = get_config();

    // Export dir must exist BEFORE spawn; degrade (no now-playing/remote)
    // rather than let uxplay exit(1) on an unwritable path.
    let exports_ok = std::fs::create_dir_all(nowplaying_dir()).is_ok();
    if exports_ok {
        clean_export_files();
    }

    let has_d3d11 = plugins
        .as_ref()
        .is_some_and(|p| p.join("libgstd3d11.dll").is_file());

    let mut cmd = build_uxplay_cmd(&exe, &cfg, has_d3d11, exports_ok);
    // The phone starts at the PC's volume, so connecting doesn't change it.
    // Without `-vol` UxPlay says 100.
    let volume = crate::audio::phone_start_volume();
    if let Some(volume) = volume {
        cmd.args(["-vol", &format!("{:.4}", (volume / 100.0).clamp(0.0, 1.0))]);
    }
    *START_VOLUME.lock().unwrap() = volume.unwrap_or(100.0);

    cmd.current_dir(&bin);

    // GStreamer needs its plugin dir and the bundled DLLs on PATH.
    if let Some(plugins) = &plugins {
        cmd.env("GST_PLUGIN_PATH", plugins)
            .env("GST_PLUGIN_SYSTEM_PATH", plugins);
    }
    let app_version = crate::uxplay::is_app(&exe);
    // Isolate GStreamer registry cache into Mirr app data if not overridden by env
    let registry = if app_version { "gst-registry-2.bin" } else { "gst-registry.bin" };
    if std::env::var_os("GST_REGISTRY_1_0").is_none() {
        if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
            let cache_path = std::path::PathBuf::from(local_app).join("Mirr").join(registry);
            if let Some(parent) = cache_path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            cmd.env("GST_REGISTRY_1_0", cache_path);
        }
    }
    let path = std::env::var("PATH").unwrap_or_default();
    cmd.env("PATH", format!("{};{}", bin.display(), path));

    // 3. Spawn child process without holding STATE.lock()
    *SESSION.lock().unwrap() = Session::new();
    #[cfg(windows)]
    let quiet = crate::announce::quiet_start();
    let started = if app_version { app_command(&cmd, &cfg) } else { Ok(cmd) }.and_then(|cmd| crate::uxplay::spawn(&cmd));
    #[cfg(windows)]
    drop(quiet);
    let (child, stdout, stderr) = match started {
        Ok(c) => c,
        Err(e) => {
            let msg = format!("failed to start AirPlay engine ({}): {e}", exe.display());
            emit_status(app, "error", &msg);
            let _ = app.emit("error", serde_json::json!({ "engine": "airplay", "message": &msg }));
            return Err(anyhow::anyhow!("{msg}"));
        }
    };

    #[cfg(windows)]
    {
        crate::embed::set_engine_pid(child.id());
        crate::embed::ensure_watcher(app.clone());
    }
    let bonjour_missing = !crate::uxplay::bonjour_installed();
    // Version 2 asks in a window of its own whether to install it.
    emit_status(app, if app_version && bonjour_missing { "asking" } else { "starting" }, &cfg.broadcast_name);

    crate::nowplaying::ensure_watcher(app.clone());
    crate::dacp::ensure_watcher(app.clone());

    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    let intentional_stop = Arc::new(AtomicBool::new(false));

    // 4. Spawn synchronized log reader and supervisor threads
    let stdout_handle = spawn_stdout_reader(app.clone(), stdout);
    let stderr_handle = spawn_stderr_reader(app.clone(), stderr);

    let child_arc = Arc::new(Mutex::new(child));
    let sup_handle = spawn_supervisor(
        app.clone(),
        generation,
        child_arc.clone(),
        stdout_handle,
        stderr_handle,
        intentional_stop.clone(),
        bonjour_missing,
    );

    // 5. Store child in STATE under brief lock; kill and wait any old child OUTSIDE the lock
    let old_to_kill = {
        let mut st = STATE.lock().unwrap();
        let old = st.airplay_rx.take();
        st.airplay_rx = Some(AirplayChild {
            child: child_arc,
            generation,
            intentional_stop,
            supervisor: Some(sup_handle),
        });
        old
    };

    if let Some(old_rx) = old_to_kill {
        old_rx.intentional_stop.store(true, Ordering::SeqCst);
        if let Ok(c) = old_rx.child.lock() {
            let _ = c.kill();
        }
        if let Some(sup) = old_rx.supervisor {
            let _ = sup.join();
        }
    }

    Ok(())
}

/// Lines UxPlay prints when the picture stops, whether or not the phone said
/// goodbye. Lines about any other connection don't count: a phone has several.
fn is_stream_stop_marker(line: &str) -> bool {
    line.contains("raop_rtp_mirror tcp socket was closed")
        || line.contains("raop_rtp_mirror exiting")
        || line.contains("connection reset")
        || line.contains("lost connection with client")
        || line.contains("client silence")
        || line.contains("stopped mirroring")
        || line.contains("video renderer reset")
}

/// What the phone does with this UxPlay, read from UxPlay's own output.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct Session {
    connections: u32,
    /// A picture is coming in.
    video: bool,
    /// There was a picture since UxPlay was started.
    had_video: bool,
    /// Music without a picture goes through UxPlay.
    music: bool,
    /// When the picture stopped, and when a phone last asked to connect.
    stopped: Option<std::time::Instant>,
    asked: Option<std::time::Instant>,
}

impl Session {
    const fn new() -> Self {
        Session { connections: 0, video: false, had_video: false, music: false, stopped: None, asked: None }
    }

    /// Takes in one line, in small letters.
    fn follow(&mut self, line: &str) {
        let now = std::time::Instant::now();
        if let Some(n) = line.split("open connections:").nth(1).and_then(|n| n.trim().parse().ok()) {
            self.connections = n;
        }
        if parse_video_size_line(line).is_some() {
            (self.video, self.had_video, self.music, self.stopped) = (true, true, false, None);
        } else if self.video && (is_stream_stop_marker(line) || self.connections == 0) {
            (self.video, self.stopped, self.asked) = (false, Some(now), None);
        }
        if line.contains("usingscreen=0") {
            self.music = true;
        } else if line.contains("connection request") {
            self.asked = Some(now);
        }
    }

    /// The picture has stopped for good and nobody else needs this UxPlay, so
    /// it can be started again for the next phone.
    fn is_over(&self) -> bool {
        let Some(stopped) = self.stopped else { return false };
        let next_one = self.asked.is_some_and(|at| at.elapsed() < Duration::from_secs(15));
        // An iPhone can keep a connection for a minute after its last picture.
        let left = self.connections == 0 || (!self.music && stopped.elapsed() > Duration::from_secs(3));
        self.had_video && !self.video && !next_one && left
    }
}

static SESSION: Mutex<Session> = Mutex::new(Session::new());
/// `after_picture` is already waiting for the end of the session.
static ENDING: AtomicBool = AtomicBool::new(false);
/// UxPlay is being started again between two sessions.
static RENEWING: AtomicBool = AtomicBool::new(false);

/// After each mirroring session UxPlay is started again. It leaves the video
/// connection half open and, if the phone left without a goodbye, its video
/// window too, and the next phone then gets sound but no picture. The entry
/// that phones see stays meanwhile, see `announce.rs`.
fn after_picture(app: &AppHandle) {
    if ENDING.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    let generation = GENERATION.load(Ordering::SeqCst);
    std::thread::spawn(move || {
        let mut away = false;
        loop {
            let session = *SESSION.lock().unwrap();
            let ours = STATE.lock().unwrap().airplay_rx.as_ref().is_some_and(|rx| rx.generation == generation);
            let Some(stopped) = session.stopped.filter(|_| ours) else {
                if ours && away {
                    #[cfg(windows)]
                    crate::embed::bring_picture_back(&app);
                }
                break;
            };
            if session.is_over() {
                renew(&app);
                break;
            }
            if !away && stopped.elapsed() > Duration::from_millis(1200) {
                away = true;
                #[cfg(windows)]
                crate::embed::put_picture_away(&app);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        ENDING.store(false, Ordering::SeqCst);
    });
}

/// Starts UxPlay again while the entry that phones see stays.
fn renew(app: &AppHandle) {
    RENEWING.store(true, Ordering::SeqCst);
    stop_airplay_receiver(app);
    let started = start_airplay_receiver(app);
    RENEWING.store(false, Ordering::SeqCst);
    if started.is_err() {
        #[cfg(windows)]
        crate::announce::clear();
    }
}

/// The PC's volume, 0 to 100, that this UxPlay tells a phone to start at.
static START_VOLUME: Mutex<f32> = Mutex::new(100.0);

/// The PC's volume is `now`, told twice a second. UxPlay takes the volume that
/// phones start at only when it is started, so it is started again once that is
/// out of date, but not while the volume still moves or a phone is connected.
pub fn keep_start_volume(app: &AppHandle, now: f32) {
    static BEFORE: Mutex<f32> = Mutex::new(-1.0);
    let before = std::mem::replace(&mut *BEFORE.lock().unwrap(), now);
    let told = *START_VOLUME.lock().unwrap();
    if (now - before).abs() >= 0.5 || (now - told).abs() < 0.5 {
        return;
    }
    let idle = || {
        let session = *SESSION.lock().unwrap();
        session.connections == 0 && session.stopped.is_none() && LAST_STATE.lock().unwrap().0 != "starting"
    };
    if !is_airplay_receiver_running() || !idle() || ENDING.swap(true, Ordering::SeqCst) {
        return;
    }
    if idle() {
        renew(app);
    }
    ENDING.store(false, Ordering::SeqCst);
}

pub fn parse_uxplay_volume_line(line: &str) -> Option<f32> {
    let lower = line.to_ascii_lowercase();
    let idx = lower.find("volume:")?;
    if idx > 0 {
        let prev = lower.as_bytes()[idx - 1];
        if !prev.is_ascii_whitespace() && prev != b':' && prev != b']' {
            return None;
        }
    }
    let rest = lower[idx + "volume:".len()..].trim_start();
    let token = rest.split(|c: char| c.is_ascii_whitespace() || c == ',' || c == ';').next()?;
    let db = token.parse::<f32>().ok()?;
    if db.is_finite() && (-145.0..=1.0).contains(&db) {
        Some(db)
    } else {
        None
    }
}

/// Picture size from UxPlay's "begin video stream wxh = 1180x2556; source ..."
/// line. It is printed again whenever the phone turns.
pub fn parse_video_size_line(line: &str) -> Option<(u32, u32)> {
    let lower = line.to_ascii_lowercase();
    let rest = &lower[lower.find("wxh =")? + "wxh =".len()..];
    let token = rest.split(';').next()?.trim();
    let (w, h) = token.split_once('x')?;
    let (w, h) = (w.trim().parse().ok()?, h.trim().parse().ok()?);
    (w > 0 && h > 0).then_some((w, h))
}

/// Last size the phone sent, for a page that attaches after the line went by.
static VIDEO_SIZE: Mutex<Option<(u32, u32)>> = Mutex::new(None);

pub fn video_size() -> Option<(u32, u32)> {
    *VIDEO_SIZE.lock().unwrap()
}

fn handle_log_line(app: &AppHandle, line: &str) {
    if let Some(entry) = crate::announce::parse(line) {
        #[cfg(windows)]
        if let Some(entry) = crate::announce::without_music(entry) {
            crate::announce::announce(entry);
        }
        return;
    }
    let l = line.to_lowercase();
    if let Some((w, h)) = parse_video_size_line(&l) {
        *VIDEO_SIZE.lock().unwrap() = Some((w, h));
        let _ = app.emit("mirror://size", json!({ "width": w, "height": h }));
    }
    if l.contains("initialized server socket") {
        emit_status(app, "ready", "");
    } else if l.contains("connection request") {
        crate::audio::phone_connected(*START_VOLUME.lock().unwrap());
        emit_status(app, "connecting", "");
        // Also tell the window watcher a mirror handshake is in flight,
        // so it polls for the engine's video window at the fast cadence
        // instead of its slow idle one (see embed::set_seeking).
        crate::embed::set_seeking(true);
    } else if l.contains("handling request get_parameter") {
        // UxPlay always answers with the volume it was started with.
        crate::audio::phone_asked_volume_again();
    }
    if let Some(db) = parse_uxplay_volume_line(&l) {
        crate::audio::apply_iphone_volume_db(app, db, crate::audio::PhoneSound::Mirroring);
    }
    let picture_stopped = {
        let mut session = SESSION.lock().unwrap();
        session.follow(&l);
        session.stopped.is_some()
    };
    if picture_stopped {
        after_picture(app);
    }
    crate::nowplaying::on_log_line(app, line);
    crate::dacp::on_log_line(app, line);
    crate::discovery::on_log_line(app, line);
}

/// Reads up to the end of a line. UxPlay 1.73 ends the lines that tell how far
/// a song has come with a carriage return only, so that counts as an end too.
fn read_log_line(reader: &mut impl BufRead, buf: &mut Vec<u8>) -> std::io::Result<usize> {
    let mut total = 0;
    loop {
        let part = match reader.fill_buf() {
            Ok(part) => part,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        let end = part.iter().position(|b| matches!(b, b'\n' | b'\r'));
        let used = end.map_or(part.len(), |i| i + 1);
        buf.extend_from_slice(&part[..used]);
        reader.consume(used);
        total += used;
        if end.is_some() || used == 0 {
            return Ok(total);
        }
    }
}

fn spawn_stdout_reader(app: AppHandle, pipe: std::fs::File) -> JoinHandle<()> {
    std::thread::Builder::new()
        .name("airplay-stdout".to_string())
        .spawn(move || {
            let mut reader = std::io::BufReader::new(pipe);
            let mut buf = Vec::new();
            loop {
                buf.clear();
                match read_log_line(&mut reader, &mut buf) {
                    Ok(0) | Err(_) => break, // EOF or unreadable pipe
                    Ok(_) => {}
                }
                let raw_line = String::from_utf8_lossy(&buf);
                let line = raw_line.trim_end();
                if !line.is_empty() {
                    handle_log_line(&app, line);
                }
            }
        })
        .expect("failed to spawn stdout reader thread")
}

fn spawn_stderr_reader(app: AppHandle, pipe: std::fs::File) -> JoinHandle<Vec<String>> {
    std::thread::Builder::new()
        .name("airplay-stderr".to_string())
        .spawn(move || {
            let mut reader = std::io::BufReader::new(pipe);
            let mut buf = Vec::new();
            let mut ring = VecDeque::with_capacity(30);
            loop {
                buf.clear();
                match read_log_line(&mut reader, &mut buf) {
                    Ok(0) | Err(_) => break, // EOF or unreadable pipe
                    Ok(_) => {}
                }
                let raw_line = String::from_utf8_lossy(&buf);
                let line = raw_line.trim_end();
                let trimmed = line.trim();
                if !trimmed.is_empty() {
                    if ring.len() >= 30 {
                        ring.pop_front();
                    }
                    ring.push_back(trimmed.to_string());
                }
                handle_log_line(&app, line);
            }
            ring.into_iter().collect()
        })
        .expect("failed to spawn stderr reader thread")
}

/// Format exit status and stderr diagnostics into a displayable string.
/// Returns `(is_abnormal, detail_message)`.
pub fn format_exit_diagnostics(exit_code: Option<i32>, stderr_lines: &[String]) -> (bool, String) {
    let is_abnormal = match exit_code {
        Some(0) => false,
        _ => true,
    };
    if !is_abnormal {
        return (false, String::new());
    }

    let code_str = match exit_code {
        Some(c) => format!("code {c}"),
        None => "signal termination".to_string(),
    };

    let detail = if !stderr_lines.is_empty() {
        let last_lines = if stderr_lines.len() > 3 {
            &stderr_lines[stderr_lines.len() - 3..]
        } else {
            &stderr_lines[..]
        };
        format!("Engine terminated ({code_str}): {}", last_lines.join(" | "))
    } else {
        format!("Engine terminated unexpectedly ({code_str})")
    };

    (true, detail)
}

fn spawn_supervisor(
    app: AppHandle,
    generation: u64,
    child: Arc<Mutex<crate::uxplay::Engine>>,
    stdout_handle: JoinHandle<()>,
    stderr_handle: JoinHandle<Vec<String>>,
    intentional_stop: Arc<AtomicBool>,
    bonjour_missing: bool,
) -> JoinHandle<()> {
    std::thread::Builder::new()
        .name("airplay-supervisor".to_string())
        .spawn(move || {
            // Feature 3: Synchronize stdout and stderr reader threads before child reap
            let _ = stdout_handle.join();
            let stderr_lines = stderr_handle.join().unwrap_or_default();

            // Feature 1: Reap child and inspect ExitStatus
            let exit_code = {
                if let Ok(c) = child.lock() {
                    c.wait().ok()
                } else {
                    None
                }
            };

            #[cfg(windows)]
            crate::embed::set_engine_pid(0);

            // Clean up STATE if generation matches
            {
                let mut st = STATE.lock().unwrap();
                if let Some(rx) = st.airplay_rx.as_ref() {
                    if rx.generation == generation {
                        st.airplay_rx = None;
                    }
                }
            }

            let was_intentional = intentional_stop.load(Ordering::SeqCst);
            let renewing = was_intentional && RENEWING.load(Ordering::SeqCst);
            #[cfg(windows)]
            if !renewing {
                crate::announce::clear();
            }
            // It gives up with code 0 too, so an end before it was ready is
            // no ordinary one.
            let never_ready = matches!(LAST_STATE.lock().unwrap().0.as_str(), "starting" | "asking");
            let ended_early = !was_intentional && exit_code == Some(0) && never_ready;
            // Version 2 ends itself after it has installed Bonjour.
            let start_again = ended_early && bonjour_missing && crate::uxplay::bonjour_installed();
            if start_again {
                emit_status(&app, "starting", "");
            } else if ended_early {
                emit_status(&app, "error", if crate::uxplay::bonjour_installed() {
                    "UxPlay ended before it was ready."
                } else {
                    "UxPlay needs Bonjour, which isn't installed. Try again and answer Yes when UxPlay asks."
                });
            } else if renewing {
                emit_status(&app, "starting", "");
            } else if was_intentional {
                emit_status(&app, "stopped", "");
            } else {
                let (is_abnormal, detail) = format_exit_diagnostics(exit_code, &stderr_lines);

                if is_abnormal {
                    eprintln!("[engines] AirPlay receiver exited abnormally: {detail}");
                    emit_status(&app, "error", &detail);
                    let _ = app.emit(
                        "error",
                        serde_json::json!({
                            "engine": "airplay",
                            "message": &detail,
                            "code": exit_code,
                            "stderr": stderr_lines,
                        }),
                    );
                } else {
                    emit_status(&app, "stopped", "");
                }
            }

            // the song on show may be one that Mirr itself receives
            if !renewing || SESSION.lock().unwrap().music {
                crate::nowplaying::on_engine_stop(&app);
            }
            crate::dacp::on_engine_stop(&app);
            if !renewing || SESSION.lock().unwrap().music {
                crate::discovery::note_client_disconnected();
                crate::discovery::emit_devices();
            }
            clean_export_files();
            if start_again {
                let _ = start_airplay_receiver(&app);
            }
        })
        .expect("failed to spawn airplay supervisor thread")
}

pub fn stop_airplay_receiver(app: &AppHandle) {
    let taken = {
        let mut st = STATE.lock().unwrap();
        let taken = st.airplay_rx.take();
        if taken.is_some() {
            #[cfg(windows)]
            crate::embed::set_engine_pid(0);
        }
        taken
    };
    if let Some(rx) = taken {
        rx.intentional_stop.store(true, Ordering::SeqCst);
        if let Ok(child) = rx.child.lock() {
            let _ = child.kill();
        }
        if let Some(sup) = rx.supervisor {
            let _ = sup.join();
        }
    } else {
        emit_status(app, "stopped", "");
    }
}

/// Start AirCast: capture this PC's audio (WASAPI loopback) and stream to `target_ip`.
pub fn start_aircast(app: &AppHandle, target_ip: &str) -> anyhow::Result<()> {
    crate::aircast::start_aircast(app, target_ip)
}

pub fn stop_aircast() {
    crate::aircast::stop_aircast();
}

/// Start the AirPlay 2 lossless audio receiver (pure Rust in-process engine).
pub fn start_airplay2_receiver(app: &AppHandle) -> anyhow::Result<()> {
    crate::airplay2::start(app.clone())
}

/// Stop the AirPlay 2 receiver.
pub fn stop_airplay2_receiver(app: &AppHandle) {
    crate::airplay2::stop(Some(app));
}

/// AirPlay 2 receiver state query.
pub fn airplay2_state() -> serde_json::Value {
    json!({
        "running": crate::airplay2::is_running()
    })
}

/// Kill every engine — call on app exit. The Job Object is the crash-path
/// backstop; this is the orderly path.
pub fn shutdown_all() {
    save_config();
    let taken_airplay = {
        let mut st = STATE.lock().unwrap();
        st.airplay_rx.take()
    };
    if let Some(rx) = taken_airplay {
        rx.intentional_stop.store(true, Ordering::SeqCst);
        if let Ok(c) = rx.child.lock() {
            let _ = c.kill();
        }
        if let Some(sup) = rx.supervisor {
            let _ = sup.join();
        }
    }

    let mut st = STATE.lock().unwrap();
    if let Some(mut c) = st.airplay2_rx.take() {
        let _ = c.kill();
        let _ = c.wait();
    }
    if let Some(mut c) = st.aircast.take() {
        let _ = c.kill();
        let _ = c.wait();
    }
    crate::airplay2::stop(None);
    crate::aircast::stop_aircast();
    crate::aircast::scrcpy::stop_scrcpy();
    clean_export_files();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(lines: &[&str]) -> Session {
        let mut s = Session::new();
        lines.iter().for_each(|l| s.follow(l));
        s
    }

    const PICTURE: [&str; 3] =
        ["open connections: 1", "connection request from phone", "begin video stream wxh = 888x1920; source 888x1920"];
    const VIDEO_CLOSED: &str = "raop_rtp_mirror tcp socket was closed by client (recv returned 0); got 0 bytes";

    #[test]
    fn a_session_is_over_when_the_phone_has_left() {
        assert!(!session(&["open connections: 1", "open connections: 0"]).is_over(), "there was no picture");
        assert!(!session(&PICTURE).is_over());
        let mut s = session(&PICTURE);
        s.follow("connection closed for socket 12");
        assert!(s.video, "a phone has more than one connection");
        s.follow(VIDEO_CLOSED);
        assert!(!s.video && !s.is_over(), "it may go on in a moment");
        s.follow("open connections: 0");
        assert!(s.is_over());
        let mut s = session(&PICTURE);
        s.follow("open connections: 0");
        assert!(s.is_over(), "gone without a word");
    }

    #[test]
    fn a_phone_that_stays_connected_is_not_thrown_out_too_soon() {
        let long_ago = std::time::Instant::now().checked_sub(Duration::from_secs(4));
        let mut s = session(&PICTURE);
        s.follow(VIDEO_CLOSED);
        s.stopped = long_ago;
        assert!(s.is_over(), "only the connection is left");
        s.follow("ct=2 spf=352 usingscreen=0 ismedia=1");
        assert!(!s.is_over(), "music goes on without the picture");
        let mut s = session(&PICTURE);
        s.follow(VIDEO_CLOSED);
        s.stopped = long_ago;
        s.follow("connection request from phone");
        assert!(!s.is_over(), "the next phone is connecting");
        s.follow(PICTURE[2]);
        assert!(s.video && s.stopped.is_none());
    }
    use std::path::Path;

    #[test]
    fn test_log_lines_end_at_a_carriage_return_too() {
        let mut from: &[u8] = b"audio progress 0:01\raudio progress 0:02\rvolume: -3.0\r\nlast";
        let mut lines = Vec::new();
        loop {
            let mut buf = Vec::new();
            if read_log_line(&mut from, &mut buf).unwrap() == 0 {
                break;
            }
            lines.push(String::from_utf8(buf).unwrap().trim_end().to_string());
        }
        assert_eq!(lines, ["audio progress 0:01", "audio progress 0:02", "volume: -3.0", "", "last"]);
    }

    #[test]
    fn test_parse_video_size_line() {
        let line = "begin video stream wxh = 1180x2556; source 1180x2556";
        assert_eq!(parse_video_size_line(line), Some((1180, 2556)));
        assert_eq!(parse_video_size_line("begin video stream wxh = 0x0; source 0x0"), None);
        assert_eq!(parse_video_size_line("audio progress 1:00"), None);
    }

    #[test]
    fn test_engine_config_default_vsync_is_true() {
        let cfg = EngineConfig::default();
        assert!(cfg.vsync, "EngineConfig default vsync must be true for 1.0x real-time playback");
        assert_eq!(cfg.fps, 60);
        assert_eq!(cfg.broadcast_name, "Mirr");
    }

    #[test]
    fn test_engine_config_serde_default_vsync() {
        let mut val = serde_json::to_value(EngineConfig::default()).unwrap();
        // Remove "vsync" key to verify #[serde(default = "default_true")]
        val.as_object_mut().unwrap().remove("vsync");
        let cfg: EngineConfig = serde_json::from_value(val).expect("deserialize config");
        assert!(cfg.vsync, "Deserialized EngineConfig without vsync field must default to true");
    }

    #[test]
    fn test_uxplay_cmd_never_syncs_the_picture_to_the_clock() {
        let mut cfg = EngineConfig::default();
        cfg.vsync = true;
        let cmd = build_uxplay_cmd(Path::new("uxplay.exe"), &cfg, false, false);
        let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();

        let vsync_pos = args.iter().position(|a| a == "-vsync");
        assert!(vsync_pos.is_some(), "UxPlay syncs unless it is told not to");

        let next_arg = vsync_pos.and_then(|idx| args.get(idx + 1));
        assert_eq!(next_arg, Some(&"no".to_string()), "a saved vsync must not bring back the frozen first picture");
    }

    #[test]
    fn test_uxplay_cmd_vsync_disabled_syntax() {
        let mut cfg = EngineConfig::default();
        cfg.vsync = !true;
        let cmd = build_uxplay_cmd(Path::new("uxplay.exe"), &cfg, false, false);
        let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();

        let vsync_pos = args.iter().position(|a| a == "-vsync");
        assert!(vsync_pos.is_some(), "Args must contain -vsync flag when disabled");
        let next_arg = vsync_pos.and_then(|idx| args.get(idx + 1));
        assert_eq!(next_arg, Some(&"no".to_string()), "When vsync is false, -vsync must be followed by no");
    }

    #[test]
    fn test_uxplay_cmd_pipeline_d3d11_hardware_acceleration_no_converter_override() {
        let cfg = EngineConfig::default();
        let cmd = build_uxplay_cmd(Path::new("uxplay.exe"), &cfg, true, false);
        let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();

        // Hardware decode and sink must be present
        assert!(args.contains(&"-vd".to_string()));
        assert!(args.contains(&"d3d11h264dec".to_string()));
        assert!(args.contains(&"-vs".to_string()));
        assert!(args.contains(&"d3d11videosink".to_string()));

        // Incompatible video converter override must NOT be injected
        let vc_flag = format!("-{}", "vc");
        let conv_plugin = format!("d3d11{}", "convert");
        assert!(!args.contains(&vc_flag), "Must not pass video converter flag");
        assert!(!args.contains(&conv_plugin), "Must not pass converter plugin to UxPlay");
    }

    #[test]
    fn test_uxplay_cmd_pipeline_without_d3d11() {
        let cfg = EngineConfig::default();
        let cmd = build_uxplay_cmd(Path::new("uxplay.exe"), &cfg, false, false);
        let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();

        let vc_flag = format!("-{}", "vc");
        assert!(!args.contains(&"-vd".to_string()));
        assert!(!args.contains(&vc_flag));
        assert!(!args.contains(&"-vs".to_string()));
    }

    #[test]
    fn test_normalize_fps() {
        assert_eq!(normalize_fps(0), 60);
        assert_eq!(normalize_fps(24), 60);
        assert_eq!(normalize_fps(30), 30);
        assert_eq!(normalize_fps(60), 60);
        assert_eq!(normalize_fps(120), 60);
    }

    #[test]
    fn test_sanitize_broadcast_name() {
        assert_eq!(sanitize_broadcast_name("  Living Room  "), "Living Room");
        assert_eq!(sanitize_broadcast_name(""), "Mirr");
        assert_eq!(sanitize_broadcast_name("   \t\n   "), "Mirr");
    }

    #[test]
    fn test_compute_preset() {
        assert_eq!(compute_preset(30, true), "30-eco");
        assert_eq!(compute_preset(30, !true), "30-eco");
        assert_eq!(compute_preset(60, true), "60-sync");
        assert_eq!(compute_preset(60, !true), "60-low");

        let cfg_sync = EngineConfig { fps: 60, vsync: true, ..Default::default() };
        assert_eq!(cfg_sync.preset_name(), "60-sync");
        let cfg_low = EngineConfig { fps: 60, vsync: !true, ..Default::default() };
        assert_eq!(cfg_low.preset_name(), "60-low");
        let cfg_eco = EngineConfig { fps: 30, vsync: !true, ..Default::default() };
        assert_eq!(cfg_eco.preset_name(), "30-eco");
    }

    #[test]
    fn test_sanitize_audio_device() {
        assert_eq!(sanitize_audio_device(""), "default");
        assert_eq!(sanitize_audio_device("   "), "default");
        assert_eq!(sanitize_audio_device("Realtek Audio"), "Realtek Audio");
    }

    #[test]
    fn test_sanitize_iphone_volume_step_and_theme() {
        assert_eq!(sanitize_iphone_volume_step(0), 5);
        assert_eq!(sanitize_iphone_volume_step(5), 5);
        assert_eq!(sanitize_iphone_volume_step(12), 12);
        assert_eq!(sanitize_iphone_volume_step(99), 50);
        assert_eq!(sanitize_bg_theme("ink"), "ink");
        assert_eq!(sanitize_bg_theme("invalid"), "horizon");
    }

    #[test]
    fn test_settings_external_file_roundtrip() {
        let temp_dir = std::env::temp_dir().join(format!("mirr-settings-test-{}", uuid::Uuid::new_v4()));
        let cfg_file = temp_dir.join("Mirr").join("settings.json");

        let mut cfg = EngineConfig::default();
        cfg.broadcast_name = "Living Room Mirr".to_string();
        cfg.fps = 30;
        cfg.iphone_volume_step = 8;
        cfg.bg_theme = "aurora".to_string();
        cfg.prefer_dolby_atmos = false;
        cfg.receiver_mode = "airplay2".to_string();

        save_config_to_path(&cfg, &cfg_file).expect("save settings file");
        let loaded = load_config_from_path(&cfg_file);
        assert_eq!(loaded, cfg);

        // Missing file returns clean defaults
        let missing = load_config_from_path(&temp_dir.join("missing.json"));
        assert_eq!(missing.iphone_volume_step, 5);
        assert_eq!(missing.bg_theme, "horizon");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_parse_uxplay_volume_line() {
        assert_eq!(parse_uxplay_volume_line("volume: -15.000000"), Some(-15.0));
        assert_eq!(parse_uxplay_volume_line("[raop] volume: 0.000000"), Some(0.0));
        assert_eq!(parse_uxplay_volume_line("volume: -144.000000"), Some(-144.0));
        assert_eq!(parse_uxplay_volume_line("initial_volume attenuation 0.0"), None);
    }

    #[test]
    fn test_format_exit_diagnostics_clean_exit() {
        let (abnormal, detail) = format_exit_diagnostics(Some(0), &[]);
        assert!(!abnormal, "Exit code 0 must not be flagged as abnormal");
        assert!(detail.is_empty(), "Clean exit detail must be empty");
    }

    #[test]
    fn test_format_exit_diagnostics_error_with_stderr() {
        let stderr = vec![
            "GStreamer-CRITICAL: d3d11videosink initialization failed".to_string(),
            "server_socket: bind failed: Address already in use".to_string(),
        ];
        let (abnormal, detail) = format_exit_diagnostics(Some(1), &stderr);
        assert!(abnormal, "Non-zero exit code must be abnormal");
        assert!(detail.contains("code 1"), "Detail must include exit code");
        assert!(detail.contains("Address already in use"), "Detail must include captured stderr");
    }

    #[test]
    fn test_format_exit_diagnostics_signal_termination() {
        let (abnormal, detail) = format_exit_diagnostics(None, &[]);
        assert!(abnormal, "Signal termination must be abnormal");
        assert!(detail.contains("signal termination"), "Detail must state signal termination");
    }

    #[test]
    fn test_format_exit_diagnostics_limits_last_lines() {
        let stderr = (1..=10).map(|i| format!("log line {i}")).collect::<Vec<_>>();
        let (abnormal, detail) = format_exit_diagnostics(Some(2), &stderr);
        assert!(abnormal);
        assert!(detail.contains("log line 10"));
        assert!(detail.contains("log line 9"));
        assert!(detail.contains("log line 8"));
        assert!(!detail.contains("log line 1 |"), "Must only include last 3 lines in summary");
    }

    #[test]
    fn test_save_config_to_path_atomic() {
        let temp_dir = std::env::temp_dir().join(format!("mirr-atomic-test-{}", uuid::Uuid::new_v4()));
        let cfg_file = temp_dir.join("subdir").join("settings.json");

        let mut cfg = EngineConfig::default();
        cfg.broadcast_name = "AtomicTest".to_string();
        cfg.fps = 30;

        // Verify creation of parent directories and atomic write
        let res = save_config_to_path(&cfg, &cfg_file);
        assert!(res.is_ok(), "save_config_to_path must succeed");
        assert!(cfg_file.is_file(), "Destination file must exist");

        // Verify loaded content
        let loaded = load_config_from_path(&cfg_file);
        assert_eq!(loaded.broadcast_name, "AtomicTest");
        assert_eq!(loaded.fps, 30);

        // Verify atomic overwrite
        cfg.broadcast_name = "UpdatedAtomic".to_string();
        assert!(save_config_to_path(&cfg, &cfg_file).is_ok());
        let reloaded = load_config_from_path(&cfg_file);
        assert_eq!(reloaded.broadcast_name, "UpdatedAtomic");

        // Ensure no lingering .tmp files in parent dir
        let parent = cfg_file.parent().unwrap();
        let tmp_files: Vec<_> = std::fs::read_dir(parent)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert_eq!(tmp_files.len(), 0, "No lingering .tmp files should exist after atomic save");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_sanitize_close_action() {
        assert_eq!(EngineConfig::default().close_action, "tray");
        assert_eq!(sanitize_close_action("tray"), "tray");
        assert_eq!(sanitize_close_action("minimize"), "minimize");
        assert_eq!(sanitize_close_action("QUIT"), "quit");
        assert_eq!(sanitize_close_action("bogus"), "tray");
    }
}

