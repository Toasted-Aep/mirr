// Mirr — Windows 11 Apple wireless bridge
// AirPlay (receive) · AirPlay 2 (audio) · AirCast (send) · LocalSend (transfer)

pub mod aircast;
pub mod airplay2;
pub mod announce;
pub mod audio;
pub mod dacp;
pub mod discovery;
#[cfg(windows)]
pub mod embed;
pub mod engines;
pub mod firewall;
pub mod localsend;
pub mod names;
pub mod network;
pub mod nowplaying;
pub mod shell;
pub mod uxplay;

use std::sync::atomic::{AtomicBool, Ordering};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Emitter, Manager};

static FORCE_QUIT: AtomicBool = AtomicBool::new(false);

#[cfg(all(windows, target_env = "msvc"))]
#[link_section = ".drectve"]
#[used]
static COFF_LINKER_DIRECTIVE: [u8; 168] = *b" /manifestdependency:\"type='win32' name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'\" ";


#[tauri::command]
fn device_name() -> String {
    localsend::device_alias()
}

#[tauri::command]
fn list_airplay_devices() -> Vec<discovery::Device> {
    discovery::airplay_devices()
}

#[tauri::command]
fn list_airplay_targets() -> Vec<discovery::Target> {
    let mut targets = discovery::raop_targets();
    for ct in aircast::discovery::list_cast_targets() {
        targets.push(discovery::Target {
            name: ct.name,
            meta: ct.meta,
            on: aircast::cast_sender::is_casting()
                && aircast::cast_sender::current_target().as_deref() == Some(&ct.addr),
            vol: 100,
            addr: ct.addr,
        });
    }
    targets
}

#[tauri::command]
fn list_localsend_peers() -> Vec<localsend::Peer> {
    localsend::peers()
}

#[tauri::command]
async fn localsend_send(target_ip: String, port: u16, path: String) -> Result<(), String> {
    localsend::send_file(&target_ip, port, &path)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn start_airplay_receiver(app: tauri::AppHandle) -> Result<(), String> {
    engines::start_airplay_receiver(&app).map_err(|e| e.to_string())
}

#[tauri::command]
fn stop_airplay_receiver(app: tauri::AppHandle) {
    engines::stop_airplay_receiver(&app);
}

#[tauri::command]
fn receiver_state() -> serde_json::Value {
    engines::receiver_state()
}

#[tauri::command]
fn network_diagnostics(app: tauri::AppHandle) -> serde_json::Value {
    engines::diagnostics(&app)
}

/// What the Windows firewall does with the programs that phones connect to.
#[tauri::command(async)]
fn firewall_state(app: tauri::AppHandle) -> serde_json::Value {
    firewall::state(engines::programs_phones_reach(&app))
}

#[tauri::command]
fn open_firewall_settings() -> Result<(), String> {
    firewall::open_settings().map_err(|e| e.to_string())
}

#[tauri::command]
fn get_settings() -> engines::EngineConfig {
    engines::get_config()
}

#[tauri::command]
fn list_audio_devices() -> Vec<audio::AudioDevice> {
    audio::list_devices()
}

#[tauri::command]
fn get_default_audio_device() -> Option<audio::AudioDevice> {
    audio::get_default_device()
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct EffectiveAudioDeviceResponse {
    device: Option<audio::AudioDevice>,
    spatial: audio::SpatialCapabilities,
}

#[tauri::command]
fn get_spatial_audio_capabilities(device_id: Option<String>) -> audio::SpatialCapabilities {
    if let Some(ref id) = device_id {
        audio::get_spatial_capabilities(Some(id.as_str()))
    } else {
        let cfg = engines::get_config();
        let (_dev, spatial) = audio::get_effective_audio_device(&cfg.audio_output_device);
        spatial
    }
}

#[tauri::command]
fn get_effective_audio_device(device_id: Option<String>) -> EffectiveAudioDeviceResponse {
    let cfg = engines::get_config();
    let configured = device_id.unwrap_or(cfg.audio_output_device);
    let (dev, spatial) = audio::get_effective_audio_device(&configured);
    EffectiveAudioDeviceResponse {
        device: dev,
        spatial,
    }
}

#[tauri::command]
fn update_settings(
    app: tauri::AppHandle,
    config: Option<engines::EngineConfig>,
    restart_receiver: Option<bool>,
    broadcast_name: Option<String>,
    fps: Option<u32>,
    vsync: Option<bool>,
    always_on_top_mirror: Option<bool>,
    auto_theater: Option<bool>,
    audio_output_device: Option<String>,
    auto_switch_audio_output: Option<bool>,
    prefer_dolby_atmos: Option<bool>,
    show_transport_controls: Option<bool>,
    receiver_mode: Option<String>,
    iphone_volume_step: Option<u32>,
    bg_theme: Option<String>,
    close_action: Option<String>,
) -> Result<engines::EngineConfig, String> {
    let cfg = if let Some(c) = config {
        c
    } else {
        let mut c = engines::get_config();
        if let Some(b) = broadcast_name { c.broadcast_name = b; }
        if let Some(f) = fps { c.fps = f; }
        if let Some(v) = vsync { c.vsync = v; }
        if let Some(a) = always_on_top_mirror { c.always_on_top_mirror = a; }
        if let Some(at) = auto_theater { c.auto_theater = at; }
        if let Some(ad) = audio_output_device { c.audio_output_device = ad; }
        if let Some(asw) = auto_switch_audio_output { c.auto_switch_audio_output = asw; }
        if let Some(pda) = prefer_dolby_atmos { c.prefer_dolby_atmos = pda; }
        if let Some(stc) = show_transport_controls { c.show_transport_controls = stc; }
        if let Some(rm) = receiver_mode { c.receiver_mode = rm; }
        if let Some(ivs) = iphone_volume_step { c.iphone_volume_step = ivs; }
        if let Some(bt) = bg_theme { c.bg_theme = bt; }
        if let Some(ca) = close_action { c.close_action = ca; }
        c
    };
    let should_restart = restart_receiver.unwrap_or(false);
    let saved = engines::set_config(cfg);
    if saved.broadcast_name != "Mirr" {
        localsend::set_custom_alias(Some(saved.broadcast_name.clone()));
    } else {
        localsend::set_custom_alias(None);
    }
    if should_restart {
        if saved.receiver_mode != "airplay2" {
            engines::stop_airplay_receiver(&app);
            // it tells the window itself when it can't start
            let _ = engines::start_airplay_receiver(&app);
        } else {
            engines::stop_airplay_receiver(&app);
        }

        if saved.receiver_mode != "airplay1" {
            engines::stop_airplay2_receiver(&app);
            if let Err(e) = engines::start_airplay2_receiver(&app) {
                let _ = app.emit(
                    "airplay2://status",
                    serde_json::json!({ "state": "error", "detail": e.to_string() }),
                );
            }
        } else {
            engines::stop_airplay2_receiver(&app);
        }
    }
    Ok(saved)
}

#[tauri::command]
fn set_always_on_top(app: tauri::AppHandle, on_top: bool) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("main") {
        win.set_always_on_top(on_top).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
fn reveal_in_explorer(path: Option<String>) -> Result<(), String> {
    let dir = localsend::downloads_dir();
    let _ = std::fs::create_dir_all(&dir);
    let canon_dir = dir.canonicalize().unwrap_or_else(|_| dir.clone());
    if let Some(p) = path.filter(|s| !s.is_empty()) {
        let target = std::path::PathBuf::from(p);
        if let Ok(canon_target) = target.canonicalize() {
            if canon_target.starts_with(&canon_dir) {
                std::process::Command::new("explorer.exe")
                    .arg(format!("/select,{}", canon_target.display()))
                    .spawn()
                    .map_err(|e| e.to_string())?;
                return Ok(());
            }
        }
    }
    std::process::Command::new("explorer.exe")
        .arg(&dir)
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
fn nowplaying_state() -> serde_json::Value {
    nowplaying::state()
}

#[tauri::command]
fn dacp_state() -> serde_json::Value {
    dacp::state()
}

#[tauri::command]
async fn dacp_command(cmd: String) -> Result<u16, String> {
    dacp::command(cmd).await
}

#[tauri::command]
fn audio_get_volume() -> Result<f32, String> {
    let dev_id = audio::effective_audio_device_id();
    audio::get_volume(dev_id.as_deref())
}

#[tauri::command]
fn audio_set_volume(pct: f32) -> Result<(), String> {
    let dev_id = audio::effective_audio_device_id();
    audio::set_volume(pct, dev_id.as_deref())
}

#[tauri::command]
async fn dacp_set_volume(pct: f32) -> Result<u16, String> {
    // The phone reports its new volume back, and the PC takes that over
    // (audio::apply_iphone_volume_db), so nothing is turned down here.
    match dacp::set_volume(pct).await {
        Ok(code) => Ok(code),
        Err(e) => {
            eprintln!("[dacp] dacp_set_volume: failed to send DACP volume: {e}");
            Ok(200)
        }
    }
}

#[tauri::command]
fn airplay2_set_paused(app: tauri::AppHandle, paused: bool) -> bool {
    audio::set_app_paused(paused);
    let _ = app.emit("airplay2://paused", serde_json::json!({ "paused": paused }));
    nowplaying::airplay2_paused(&app, paused);
    paused
}

/// Control the phone's player in an AirPlay 2 session. The names are matched
/// here and never passed on.
#[tauri::command]
async fn airplay2_remote(cmd: String) -> Result<u16, String> {
    use openairplay2::RemoteCommand as Cmd;
    let command = match cmd.as_str() {
        "play" => Cmd::Play,
        "pause" => Cmd::Pause,
        "next" => Cmd::NextTrack,
        "previous" => Cmd::PreviousTrack,
        _ => return Err(format!("command not allowed: {cmd}")),
    };
    if command == Cmd::Play {
        audio::set_app_paused(false); // in case the pause was only on this side
    }
    airplay2::remote_send(command).await
}

/// Move the phone's player to a position in the current song.
#[tauri::command]
async fn airplay2_seek(seconds: f64) -> Result<u16, String> {
    // Also rejects NaN, which no range contains.
    if !(0.0..=604_800.0).contains(&seconds) {
        return Err("invalid position".into());
    }
    let position = std::time::Duration::from_secs_f64(seconds);
    airplay2::remote_send(openairplay2::RemoteCommand::SeekTo(position)).await
}

#[tauri::command]
fn airplay2_remote_state() -> serde_json::Value {
    airplay2::remote_state()
}

/// Go straight to a song of the phone's queue, by the id it was listed with.
#[tauri::command]
async fn airplay2_play_queued(id: String) -> Result<u16, String> {
    airplay2::play_queued(&id).await
}

/// Skip several songs at once, for a phone that can't be sent straight to one.
#[tauri::command]
async fn airplay2_skip(count: u8) -> Result<u16, String> {
    if !(1..=30).contains(&count) {
        return Err("invalid count".into());
    }
    airplay2::skip(count).await
}

/// The songs after the current one: [{ id, title, artist, cover }], soonest first.
#[tauri::command]
fn airplay2_up_next() -> serde_json::Value {
    airplay2::up_next()
}

#[tauri::command]
async fn dacp_play_pause() -> Result<u16, String> {
    dacp::command("playpause".into()).await
}

#[tauri::command]
async fn dacp_next() -> Result<u16, String> {
    dacp::command("nextitem".into()).await
}

#[tauri::command]
async fn dacp_prev() -> Result<u16, String> {
    dacp::command("previtem".into()).await
}

#[tauri::command]
fn start_aircast(app: tauri::AppHandle, target_ip: String) -> Result<(), String> {
    engines::start_aircast(&app, &target_ip).map_err(|e| e.to_string())
}

#[tauri::command]
fn stop_aircast() {
    engines::stop_aircast();
}

/// Volume of the speaker being cast to. Quietly ignores a speaker that isn't
/// the current one, so a late slider event can't change the wrong device.
#[tauri::command(async)]
fn aircast_set_volume(target: String, volume: u8) -> Result<(), String> {
    if aircast::cast_sender::current_target().as_deref() != Some(target.as_str()) {
        return Ok(());
    }
    aircast::cast_sender::set_volume(f32::from(volume.min(100)) / 100.0).map_err(|e| e.to_string())
}

#[tauri::command]
fn aircast_state() -> serde_json::Value {
    aircast::aircast_state()
}

#[tauri::command]
fn list_cast_targets() -> Vec<aircast::discovery::CastTarget> {
    aircast::discovery::list_cast_targets()
}

#[tauri::command]
fn scrcpy_start(app: tauri::AppHandle, target: Option<String>) -> Result<(), String> {
    aircast::scrcpy::start_scrcpy(&app, target).map_err(|e| e.to_string())
}

#[tauri::command]
fn scrcpy_stop() {
    aircast::scrcpy::stop_scrcpy();
}

#[tauri::command]
fn scrcpy_status() -> bool {
    aircast::scrcpy::is_scrcpy_running()
}

/// Android mirroring needs scrcpy, which Mirr doesn't bundle.
#[tauri::command]
fn scrcpy_installed(app: tauri::AppHandle) -> bool {
    aircast::scrcpy::find_scrcpy(Some(&app)).is_some()
}

/// Size of the picture the phone last sent, for a page that attaches late.
#[tauri::command]
fn mirror_size() -> Option<(u32, u32)> {
    engines::video_size()
}

#[tauri::command(async)]
fn scrcpy_list_devices(app: tauri::AppHandle) -> Vec<aircast::scrcpy::AdbDevice> {
    aircast::scrcpy::list_adb_devices(Some(&app))
}

#[tauri::command]
fn scrcpy_connect_wireless(app: tauri::AppHandle, ip: String) -> Result<String, String> {
    aircast::scrcpy::connect_wireless_adb(Some(&app), &ip).map_err(|e| e.to_string())
}

#[tauri::command]
fn start_airplay2_receiver(app: tauri::AppHandle) -> Result<(), String> {
    engines::start_airplay2_receiver(&app).map_err(|e| e.to_string())
}

#[tauri::command]
fn stop_airplay2_receiver(app: tauri::AppHandle) {
    engines::stop_airplay2_receiver(&app);
}

#[tauri::command]
fn airplay2_state() -> serde_json::Value {
    engines::airplay2_state()
}

/// The frontend reports where the mirror video should be docked, in physical
/// pixels relative to the main window's client area. `zoom` is percent (100 = fit).
#[tauri::command]
fn set_video_rect(x: i32, y: i32, w: i32, h: i32, radius: i32, zoom: i32) {
    #[cfg(windows)]
    embed::set_target_rect(x, y, w, h, radius, zoom);
    #[cfg(not(windows))]
    let _ = (x, y, w, h, radius, zoom);
}

/// Hide/show the docked video when the user switches panes — the native child
/// window would otherwise paint over every view.
#[tauri::command]
fn set_video_visible(visible: bool) {
    #[cfg(windows)]
    embed::set_video_visible(visible);
    #[cfg(not(windows))]
    let _ = visible;
}

#[tauri::command]
fn mirror_active() -> bool {
    #[cfg(windows)]
    return embed::mirror_active();
    #[cfg(not(windows))]
    false
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // MIRR_OFFLINE=1 opens no network ports, for trying the interface out
    // beside a running Mirr.
    let offline = std::env::var_os("MIRR_OFFLINE").is_some();
    #[cfg(windows)]
    let Some(show_requests) = shell::first_copy(offline) else {
        return;
    };
    #[cfg(windows)]
    unsafe {
        let _ = windows::Win32::System::Console::FreeConsole();
    }
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            // Set AppHandle for live discovery event emission
            discovery::set_app_handle(app.handle().clone());
            #[cfg(windows)]
            show_requests.answer(app.handle().clone());
            // Sync persisted broadcast name with LocalSend before starting discovery
            let initial_cfg = engines::get_config();
            if initial_cfg.broadcast_name != "Mirr" {
                localsend::set_custom_alias(Some(initial_cfg.broadcast_name));
            } else {
                localsend::set_custom_alias(None);
            }
            if !offline {
                // mDNS discovery of AirPlay screen receivers + RAOP audio targets
                if let Err(e) = discovery::start() {
                    eprintln!("[discovery] {e}");
                }
                // LocalSend multicast discovery + HTTP receive server
                localsend::start(app.handle().clone());
                // AirCast: HTTP chunked stream server, Google Cast discovery, DIAL/SSDP responders
                aircast::init(&app.handle().clone());
            }
            // Windows audio output device watcher & auto-switching
            audio::ensure_watcher(app.handle().clone());
            // Auto-start engines based on configured receiver_mode
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                // Another PC may be called the same. Better to know before the
                // phones hear the name for the first time.
                discovery::wait_for_names(&engines::get_config().broadcast_name);
                names::avoid_clash(&handle);
                if !offline {
                    network::watch(handle.clone());
                }
                let mode = engines::get_config().receiver_mode;
                // The embedded AirPlay 2 receiver ("Mirr Audio" on port 7000)
                if mode != "airplay1" && !offline {
                    let handle = handle.clone();
                    std::thread::spawn(move || {
                        if let Err(e) = engines::start_airplay2_receiver(&handle) {
                            let _ = handle.emit(
                                "airplay2://status",
                                serde_json::json!({ "state": "error", "detail": e.to_string() }),
                            );
                        }
                    });
                }
                if mode != "airplay2" {
                    // it tells the window itself when it can't start
                    let _ = engines::start_airplay_receiver(&handle);
                }
            });
            // System tray icon so closing to tray keeps Mirr accessible and running quietly
            let show_item = MenuItem::with_id(app, "tray_show", "Show Mirr", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "tray_quit", "Quit Mirr", true, None::<&str>)?;
            let tray_menu = Menu::with_items(app, &[&show_item, &quit_item])?;
            let mut tray_builder = TrayIconBuilder::with_id("mirr-tray")
                .tooltip("Mirr — AirPlay & LocalSend")
                .menu(&tray_menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "tray_show" => {
                        if let Some(win) = app.get_webview_window("main") {
                            let _ = win.show();
                            let _ = win.unminimize();
                            let _ = win.set_focus();
                        }
                    }
                    "tray_quit" => {
                        FORCE_QUIT.store(true, Ordering::SeqCst);
                        engines::shutdown_all();
                        app.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        let app = tray.app_handle();
                        if let Some(win) = app.get_webview_window("main") {
                            let _ = win.show();
                            let _ = win.unminimize();
                            let _ = win.set_focus();
                        }
                    }
                });
            if let Some(icon) = app.default_window_icon().cloned() {
                tray_builder = tray_builder.icon(icon);
            }
            let _ = tray_builder.build(app)?;

            Ok(())
        })
        .on_window_event(|window, event| {
            // The settings window closes like any other; only the main window
            // carries the engines and the close-button choice.
            if window.label() == "menu" {
                match event {
                    tauri::WindowEvent::Focused(false) => {
                        // the focus may only be on its way into the menu's page
                        let app = window.app_handle().clone();
                        std::thread::spawn(move || {
                            std::thread::sleep(std::time::Duration::from_millis(40));
                            shell::menu_left(&app);
                        });
                    }
                    tauri::WindowEvent::CloseRequested { api, .. } => {
                        api.prevent_close();
                        let _ = shell::close_menu(window.app_handle());
                    }
                    _ => {}
                }
                return;
            }
            if window.label() != "main" {
                return;
            }
            match event {
            // Persist settings on every close attempt, then honor close_action
            // ("tray" hides to system tray, "minimize" minimizes to taskbar, "quit" exits).
            tauri::WindowEvent::CloseRequested { api, .. } => {
                engines::save_config();
                if !FORCE_QUIT.load(Ordering::SeqCst) {
                    match engines::get_config().close_action.as_str() {
                        "tray" => {
                            api.prevent_close();
                            let _ = window.hide();
                            return;
                        }
                        "minimize" => {
                            api.prevent_close();
                            let _ = window.minimize();
                            return;
                        }
                        _ => {}
                    }
                }
                engines::shutdown_all();
            }
            tauri::WindowEvent::Destroyed => {
                engines::shutdown_all();
                window.app_handle().exit(0);
            }
            _ => {}
            }
        })
        .invoke_handler(tauri::generate_handler![
            device_name,
            list_airplay_devices,
            list_airplay_targets,
            list_localsend_peers,
            localsend_send,
            start_airplay_receiver,
            stop_airplay_receiver,
            receiver_state,
            network_diagnostics,
            firewall_state,
            open_firewall_settings,
            get_settings,
            update_settings,
            set_always_on_top,
            shell::set_window_shape,
            shell::fit_video,
            shell::bring_forward,
            shell::hide_window,
            shell::set_fullscreen,
            shell::fullscreen_probe,
            shell::prepare_menu,
            shell::popup_menu,
            shell::menu_request,
            shell::place_menu,
            shell::show_menu,
            shell::menu_pick,
            shell::hide_menu,
            shell::open_settings,
            shell::accent_color,
            reveal_in_explorer,
            nowplaying_state,
            dacp_state,
            dacp_command,
            dacp_set_volume,
            dacp_play_pause,
            dacp_next,
            dacp_prev,
            start_aircast,
            stop_aircast,
            aircast_state,
            aircast_set_volume,
            list_cast_targets,
            scrcpy_start,
            scrcpy_stop,
            scrcpy_status,
            scrcpy_list_devices,
            scrcpy_installed,
            mirror_size,
            scrcpy_connect_wireless,
            start_airplay2_receiver,
            stop_airplay2_receiver,
            airplay2_state,
            airplay2_set_paused,
            airplay2_remote,
            airplay2_seek,
            airplay2_remote_state,
            airplay2_up_next,
            airplay2_play_queued,
            airplay2_skip,
            set_video_rect,
            set_video_visible,
            mirror_active,
            list_audio_devices,
            get_default_audio_device,
            get_effective_audio_device,
            get_spatial_audio_capabilities,
            audio_get_volume,
            audio_set_volume,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Mirr");
}
