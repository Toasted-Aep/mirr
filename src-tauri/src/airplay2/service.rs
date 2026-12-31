//! AirPlay 2 Receiver Service Supervisor for Mirr.
//!
//! Owns the Tokio worker hosting the embedded `openairplay2` receiver:
//! - Configures the receiver with `.advertise(false)` to bypass Avahi.
//! - Publishes `_airplay._tcp` on port 7000 using `mdns-sd` with the TXT records.
//! - Bridges session events (`Metadata`, `Artwork`, `Progress`, `Volume`, `Paused`, `SessionStarted`, `SessionEnded`)
//!   to Tauri events, Now Playing, system volume, and the frontend.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use once_cell::sync::Lazy;
use base64::Engine;
use mdns_sd::ServiceInfo;
use openairplay2::server::{serve, Context};
use openairplay2::{
    txt_records, Event, Identity, Receiver, RemoteCommand, RemoteControl, SinkFactory,
};
use serde_json::json;
use tauri::{AppHandle, Emitter};

use crate::airplay2::sink::WasapiSink;

static RUNNING: AtomicBool = AtomicBool::new(false);
static LISTENER_ACTIVE: AtomicBool = AtomicBool::new(false);
static ANNOUNCED: Mutex<Option<Announced>> = Mutex::new(None);
static SHUTDOWN_TX: Mutex<Option<tokio::sync::oneshot::Sender<()>>> = Mutex::new(None);
static DEDICATED_DAEMON: Mutex<Option<mdns_sd::ServiceDaemon>> = Mutex::new(None);
static SHUTDOWN_NOTIFY: Lazy<Arc<tokio::sync::Notify>> = Lazy::new(|| Arc::new(tokio::sync::Notify::new()));
static START_LOCK: Mutex<()> = Mutex::new(());
/// Counts the starts, so that a receiver that ends late knows it was replaced.
static RUN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The phone's player, while an AirPlay 2 session lets Mirr control it.
static REMOTE: Mutex<Option<RemoteControl>> = Mutex::new(None);
/// The command numbers that player says it takes. None until it has said, and
/// it may never say.
static OFFERED: Mutex<Option<Vec<u32>>> = Mutex::new(None);
/// The songs that come next on the phone. Empty when it doesn't say.
static UP_NEXT: Mutex<Vec<openairplay2::QueueItem>> = Mutex::new(Vec::new());
/// When the session began, for the times in the log below.
static SESSION_AT: Mutex<Option<std::time::Instant>> = Mutex::new(None);

/// Snapshot, and the payload of `airplay2://remote`:
/// { available: bool, commands: null | [number] }.
pub fn remote_state() -> serde_json::Value {
    json!({
        "available": REMOTE.lock().unwrap().is_some(),
        "commands": *OFFERED.lock().unwrap(),
    })
}

/// Snapshot, and the payload of `airplay2://upnext`: [{ id, title, artist, cover }],
/// soonest first. The id is the phone's own name for that place in its queue. The cover is an image address the page can show, or null.
pub fn up_next() -> serde_json::Value {
    let songs = UP_NEXT.lock().unwrap();
    songs
        .iter()
        .map(|song| {
            let data = &song.cover.data;
            let cover = if !data.is_empty() {
                let kind = match data[0] {
                    0xff => "jpeg",
                    0x89 => "png",
                    _ => "webp",
                };
                let data = base64::engine::general_purpose::STANDARD.encode(data);
                Some(format!("data:image/{kind};base64,{data}"))
            } else {
                Some(song.cover.url.clone()).filter(|url| !url.is_empty())
            };
            json!({ "id": song.id, "title": song.title, "artist": song.artist, "cover": cover })
        })
        .collect()
}

fn set_up_next(app: &AppHandle, songs: Vec<openairplay2::QueueItem>) {
    let mut current = UP_NEXT.lock().unwrap();
    if *current == songs {
        return;
    }
    *current = songs;
    drop(current);
    let _ = app.emit("airplay2://upnext", up_next());
}

/// Announce this receiver again. A phone tells it about its queue only while
/// it says that other devices' remotes can reach the phone through it, which
/// is so while music plays here.
fn announce(playing: bool) {
    let mut announced = ANNOUNCED.lock().unwrap();
    let Some(service) = announced.as_mut() else {
        return; // stopped, and no longer announced
    };
    service.playing = playing;
    if std::env::var_os("MIRR_OFFLINE").is_some() {
        return; // only tried out, see `lib.rs`
    }
    let daemon = crate::discovery::shared_daemon().or(DEDICATED_DAEMON.lock().unwrap().clone());
    if let Some(daemon) = daemon {
        if let Err(e) = service.info().and_then(|info| Ok(daemon.register(info)?)) {
            eprintln!("[airplay2::service] mDNS register failed: {e}");
        }
    }
}

/// This PC has other addresses now: tell the phones, under the same name.
pub fn network_changed() {
    let playing = ANNOUNCED.lock().unwrap().as_ref().map(|service| service.playing);
    if let Some(playing) = playing {
        announce(playing);
    }
}

/// Take the announcement back.
fn withdraw() {
    let dedicated = DEDICATED_DAEMON.lock().unwrap().take();
    let daemon = crate::discovery::shared_daemon().or(dedicated);
    if let (Some(daemon), Some(service)) = (daemon, ANNOUNCED.lock().unwrap().take()) {
        let _ = daemon.unregister(&format!("{}.{SERVICE_TYPE}", service.name));
    }
}

const SERVICE_TYPE: &str = "_airplay._tcp.local.";

/// What the phones are told about the music receiver.
struct Announced {
    name: String,
    host: String,
    /// While a phone plays, Mirr says so in other flags.
    playing: bool,
    idle_props: HashMap<String, String>,
    playing_props: HashMap<String, String>,
}

impl Announced {
    /// With all addresses this PC has right now. The library sends each one
    /// only into its own network, so a virtual machine's does no harm.
    fn info(&self) -> anyhow::Result<ServiceInfo> {
        let addresses: Vec<std::net::IpAddr> = crate::network::addresses().into_iter().map(Into::into).collect();
        let props = if self.playing { &self.playing_props } else { &self.idle_props };
        ServiceInfo::new(SERVICE_TYPE, &self.name, &self.host, &addresses[..], 7000, Some(props.clone()))
            .map_err(|e| anyhow::anyhow!("Failed to construct ServiceInfo for mDNS: {e}"))
    }
}

/// The device ID and the host name that phones tell this PC from others by.
/// Both come from the receiver's own key, which is made once per PC and kept.
fn own_ids(public_key: &[u8; 32]) -> ([u8; 6], String) {
    let k = public_key;
    // 02 at the front: made up, not a network card's number
    let mac = [0x02, k[0], k[1], k[2], k[3], k[4]];
    let host: String = k[..6].iter().map(|b| format!("{b:02x}")).collect();
    (mac, format!("mirr-{host}.local."))
}

/// Ask the phone's player to do something. Returns the status it answered
/// with. Typed on purpose: nothing from the page's text reaches the phone.
pub async fn remote_send(command: RemoteCommand) -> Result<u16, String> {
    let remote = REMOTE.lock().unwrap().clone();
    let Some(remote) = remote else {
        return Err("remote not available".into());
    };
    let name = format!("{command:?}");
    let result = remote.send(command).await.map_err(|e| e.to_string());
    log_remote(&format!("{name} -> {result:?}"), false);
    result
}

/// Ask the phone to go straight to a song of its queue. Only for one that the
/// phone itself listed, so the page can't make up what is sent.
pub async fn play_queued(id: &str) -> Result<u16, String> {
    let listed = UP_NEXT.lock().unwrap().iter().any(|song| song.id == id);
    if !listed || id.is_empty() {
        return Err("not in the queue".into());
    }
    remote_send(RemoteCommand::PlayQueued(id.to_owned())).await
}

/// Skip this many songs, silently: the ones in between are not meant to be
/// heard. Stops at the first skip that the phone doesn't take.
pub async fn skip(count: u8) -> Result<u16, String> {
    let _quiet = crate::audio::hush();
    let mut answer = Err("nothing to skip".into());
    for _ in 0..count {
        answer = remote_send(RemoteCommand::NextTrack).await;
        if !matches!(answer, Ok(200..=299)) {
            break;
        }
    }
    // The last of the skipped songs may still be arriving.
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    answer
}

/// The current session's exchange with the phone, in
/// %LOCALAPPDATA%\Mirr\phone-controls.log. Phones and music apps differ in
/// what they accept, and this shows which side refused. Never song details.
fn log_remote(line: &str, fresh: bool) {
    use std::io::Write;
    let mut at = SESSION_AT.lock().unwrap();
    if fresh {
        *at = Some(std::time::Instant::now());
    }
    let secs = at.map_or(0.0, |t| t.elapsed().as_secs_f32());
    let path = crate::engines::nowplaying_dir().with_file_name("phone-controls.log");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(!fresh)
        .truncate(fresh)
        .open(path);
    if let Ok(mut file) = file {
        let _ = writeln!(file, "{secs:8.1}s  {line}");
    }
}

/// Build an `openairplay2::Config` that preserves transient SRP pairing (`3939`)
/// and exact `/info` compatibility with `openairplay2`.
///
/// NOTE: Do NOT set HomeKit (`1 << 46`), MFi (`1 << 51`), bit 56, or `AudioAccessory6,1`:
/// `openairplay2` does not implement `/pair-verify` or HomeKit/MFi auth, so setting
/// those bits causes iOS to reject the connection immediately. Spatial/Atmos routing is
/// still advertised via `a2_name` and handled by `WasapiSink`.
pub fn build_airplay2_config(
    a2_name: &str,
    base: &openairplay2::Config,
    _spatial: &crate::audio::SpatialCapabilities,
) -> openairplay2::Config {
    let mut cfg = base.clone();
    cfg.name = a2_name.to_string();
    cfg
}

/// Bind an IPv4 TCP listener on `0.0.0.0:port` first so accepted LAN sockets report
/// a native `IpAddr::V4` local address inside `openairplay2` (`Session::setup_timing`
/// and `Session::setup_streams`). On Windows, dual-stack `[::]:port` sockets yield
/// IPv4-mapped `::ffff:a.b.c.d` addresses that fail `TcpListener::bind`/`UdpSocket::bind`
/// with `WSAEADDRNOTAVAIL` (10049) when `openairplay2` opens its event/data/control ports.
fn try_bind_ipv4_or_v6(port: u16) -> std::io::Result<std::net::TcpListener> {
    match std::net::TcpListener::bind(("0.0.0.0", port)) {
        Ok(listener) => {
            listener.set_nonblocking(true)?;
            return Ok(listener);
        }
        Err(e)
            if e.kind() != std::io::ErrorKind::AddrNotAvailable
                && e.kind() != std::io::ErrorKind::Unsupported =>
        {
            return Err(e);
        }
        Err(_) => {}
    }

    let sock = socket2::Socket::new(
        socket2::Domain::IPV6,
        socket2::Type::STREAM,
        Some(socket2::Protocol::TCP),
    )?;
    let _ = sock.set_only_v6(false);
    let addr6 = std::net::SocketAddr::from((std::net::Ipv6Addr::UNSPECIFIED, port));
    sock.bind(&addr6.into())?;
    sock.listen(128)?;
    let listener: std::net::TcpListener = sock.into();
    listener.set_nonblocking(true)?;
    Ok(listener)
}

fn bind_airplay2_listener(port: u16) -> anyhow::Result<std::net::TcpListener> {
    for attempt in 0..15 {
        match try_bind_ipv4_or_v6(port) {
            Ok(listener) => return Ok(listener),
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse && attempt < 14 => {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(e) => {
                return Err(anyhow::anyhow!(
                    "Failed to bind AirPlay 2 control port {port}: {e}"
                ));
            }
        }
    }
    unreachable!()
}

pub fn is_running() -> bool {
    RUNNING.load(Ordering::SeqCst)
}

pub fn stop(app: Option<&AppHandle>) {
    if !RUNNING.swap(false, Ordering::SeqCst) {
        return;
    }

    if let Some(tx) = SHUTDOWN_TX.lock().unwrap().take() {
        let _ = tx.send(());
    }

    withdraw();

    if let Some(app) = app {
        let _ = app.emit("airplay2://status", json!({ "state": "stopped", "detail": "" }));
        let _ = app.emit("airplay2://session", json!({ "active": false }));
        crate::nowplaying::airplay2_session_ended(app);
        crate::discovery::note_client_disconnected();
        crate::discovery::emit_devices();
    }
}

/// Non-blocking async helper: waits for background receiver task to drop listener.
pub async fn wait_for_stop() {
    if !LISTENER_ACTIVE.load(Ordering::SeqCst) {
        return;
    }
    let _ = tokio::time::timeout(
        std::time::Duration::from_millis(500),
        SHUTDOWN_NOTIFY.notified(),
    ).await;
}

/// Async non-blocking stop: initiates stop and awaits listener release asynchronously.
pub async fn stop_async(app: Option<&AppHandle>) {
    stop(app);
    wait_for_stop().await;
}

pub fn start(app: AppHandle) -> anyhow::Result<()> {
    // Also held while an earlier receiver clears up after itself, see below.
    let _lock = START_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    if RUNNING.load(Ordering::SeqCst) {
        return Ok(()); // already running
    }

    let cfg = crate::engines::get_config();
    let broadcast_name = if cfg.broadcast_name.trim().is_empty() {
        "Mirr".to_string()
    } else {
        cfg.broadcast_name.trim().to_string()
    };

    // Check spatial audio & Dolby Atmos capabilities on the active/effective audio endpoint
    let (effective_device, spatial_caps) = crate::audio::get_effective_audio_device(&cfg.audio_output_device);
    let effective_target_device = effective_device.as_ref().map(|d| d.id.clone());

    let a2_name = if spatial_caps.is_dolby_atmos {
        format!("{broadcast_name} (Dolby Atmos)")
    } else if spatial_caps.is_spatial_supported {
        format!("{broadcast_name} Spatial Audio")
    } else {
        format!("{broadcast_name} Audio")
    };

    let identity_dir = crate::engines::nowplaying_dir();
    let _ = std::fs::create_dir_all(&identity_dir);
    let identity_path = identity_dir.join("airplay2-identity");

    let identity = Identity::load_or_create(&identity_path)
        .map_err(|e| anyhow::anyhow!("Failed to load receiver identity: {e}"))?;
    let (mac, host) = own_ids(&identity.public_key());

    let base_receiver = Receiver::builder()
        .name(&a2_name)
        .port(7000)
        .mac(mac)
        .identity_path(&identity_path)
        .advertise(false)
        .build()
        .map_err(|e| anyhow::anyhow!("Failed to build AirPlay 2 receiver: {e}"))?;
    crate::discovery::own_id(&base_receiver.config().device_id());

    let mut config = build_airplay2_config(&a2_name, base_receiver.config(), &spatial_caps);
    let _ = &mut config;

    // Generate TXT records matching the receiver's actual /info capabilities
    // (no spoofed HomeKit/MFi flags so iOS uses transient SRP pairing 3939).
    let props = |config: &openairplay2::Config| {
        let mut props = HashMap::new();
        for rec in txt_records(config, &identity) {
            if let Some((k, v)) = rec.split_once('=') {
                props.insert(k.to_string(), v.to_string());
            }
        }
        props
    };
    let mut playing = config.clone();
    playing.status_flags |= openairplay2::RELAY_FLAG;

    let service = Announced {
        name: a2_name.clone(),
        host,
        playing: false,
        idle_props: props(&config),
        playing_props: props(&playing),
    };

    openairplay2::set_start_volume(crate::audio::music_start_volume);

    // STEP 1: BIND PORT 7000 TCP LISTENER FIRST
    // If this fails, no mDNS is registered and RUNNING is NOT flipped to true.
    let std_listener = match bind_airplay2_listener(7000) {
        Ok(l) => l,
        Err(e) => {
            RUNNING.store(false, Ordering::SeqCst);
            LISTENER_ACTIVE.store(false, Ordering::SeqCst);
            return Err(e);
        }
    };

    let this_run = RUN.fetch_add(1, Ordering::SeqCst) + 1;

    // STEP 2: REGISTER mDNS ADVERTISEMENT AFTER SUCCESSFUL BIND
    if crate::discovery::shared_daemon().is_none() && std::env::var_os("MIRR_OFFLINE").is_none() {
        *DEDICATED_DAEMON.lock().unwrap() = mdns_sd::ServiceDaemon::new().ok();
    }
    *ANNOUNCED.lock().unwrap() = Some(service);
    announce(false);

    // STEP 3: FLIP STATE ATOMICS & SETUP CHANNELS
    RUNNING.store(true, Ordering::SeqCst);
    LISTENER_ACTIVE.store(true, Ordering::SeqCst);

    let (shutdown_tx, mut shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    *SHUTDOWN_TX.lock().unwrap() = Some(shutdown_tx);

    let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel::<Event>();

    let app_clone = app.clone();
    let spatial_caps_clone = spatial_caps.clone();

    // STEP 4: SPAWN RECEIVER LOOP ON TOKIO RUNTIME
    tauri::async_runtime::spawn(async move {
        let listener = match tokio::net::TcpListener::from_std(std_listener) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("[airplay2] Failed to convert std listener: {e}");
                LISTENER_ACTIVE.store(false, Ordering::SeqCst);
                RUNNING.store(false, Ordering::SeqCst);
                withdraw();
                let _ = SHUTDOWN_TX.lock().unwrap().take();
                SHUTDOWN_NOTIFY.notify_waiters();
                let _ = app_clone.emit("airplay2://status", json!({ "state": "error", "detail": e.to_string() }));
                return;
            }
        };

        let _ = app_clone.emit(
            "airplay2://status",
            json!({
                "state": "ready",
                "name": a2_name,
                "dolbyAtmos": spatial_caps_clone.is_dolby_atmos,
                "spatialAudio": spatial_caps_clone.is_spatial_supported,
                "spatialTechnology": spatial_caps_clone.spatial_technology,
                "simulatedSpeaker": if spatial_caps_clone.is_dolby_atmos {
                    "HomePod (Dolby Atmos Simulated Speaker)"
                } else if spatial_caps_clone.is_spatial_supported {
                    "Spatial Audio Speaker"
                } else {
                    "Stereo Lossless Speaker"
                }
            }),
        );

        // Event processing task
        let app_events = app_clone.clone();
        let session_spatial = spatial_caps_clone.clone();
        tokio::spawn(async move {
            while let Some(event) = event_rx.recv().await {
                match event {
                    Event::SessionStarted { rate, channels, peer } => {
                        crate::audio::music_started();
                        crate::audio::set_app_paused(false);
                        let clean_peer = match peer {
                            std::net::IpAddr::V6(v6) => v6.to_ipv4_mapped().map(std::net::IpAddr::V4).unwrap_or(peer),
                            std::net::IpAddr::V4(_) => peer,
                        };
                        let peer_str = clean_peer.to_string();

                        let _ = app_events.emit(
                            "airplay2://status",
                            json!({
                                "state": "streaming",
                                "peer": peer_str,
                                "dolbyAtmos": session_spatial.is_dolby_atmos,
                                "spatialTechnology": session_spatial.spatial_technology,
                            }),
                        );
                        let _ = app_events.emit(
                            "airplay2://session",
                            json!({
                                "active": true,
                                "peer": peer_str,
                                "rate": rate,
                                "channels": channels,
                                "dolbyAtmos": session_spatial.is_dolby_atmos,
                                "spatialAudio": session_spatial.is_spatial_supported,
                                "spatialTechnology": session_spatial.spatial_technology,
                                "simulatedSpeaker": if session_spatial.is_dolby_atmos {
                                    "HomePod (Dolby Atmos Simulated Speaker)"
                                } else if session_spatial.is_spatial_supported {
                                    "Spatial Audio Speaker"
                                } else {
                                    "Stereo Lossless Speaker"
                                }
                            }),
                        );
                        crate::discovery::note_client_connected(Some(&peer_str), None, None, None);
                        crate::nowplaying::airplay2_session_started(&app_events);
                        log_remote("session started", true);
                        announce(true);
                        set_up_next(&app_events, Vec::new());
                    }
                    Event::Metadata { title, artist, album } => {
                        let _ = app_events.emit(
                            "airplay2://metadata",
                            json!({
                                "title": title,
                                "artist": artist,
                                "album": album
                            }),
                        );
                        crate::nowplaying::airplay2_metadata(
                            &app_events,
                            title.as_deref(),
                            artist.as_deref(),
                            album.as_deref(),
                        );
                    }
                    Event::Artwork { content_type, data } => {
                        let b64 = base64::engine::general_purpose::STANDARD.encode(&data);
                        let data_url = if data.is_empty() {
                            None
                        } else {
                            Some(format!("data:{content_type};base64,{b64}"))
                        };
                        let _ = app_events.emit(
                            "airplay2://artwork",
                            json!({
                                "contentType": content_type,
                                "dataUrl": data_url
                            }),
                        );
                        crate::nowplaying::airplay2_artwork(&app_events, data_url);
                    }
                    Event::Progress { elapsed, duration } => {
                        let elapsed_secs = elapsed.as_secs_f64();
                        let duration_secs = duration.as_secs_f64();
                        let pct = if duration_secs > 0.0 {
                            (elapsed_secs / duration_secs).min(1.0) as f32
                        } else {
                            0.0
                        };
                        let _ = app_events.emit(
                            "airplay2://progress",
                            json!({
                                "elapsed": elapsed.as_secs(),
                                "duration": duration.as_secs(),
                                "elapsedSecs": elapsed_secs,
                                "durationSecs": duration_secs,
                                "percent": pct
                            }),
                        );
                        crate::nowplaying::airplay2_progress(
                            &app_events,
                            elapsed.as_secs(),
                            duration.as_secs(),
                        );
                    }
                    Event::Volume { db } => {
                        let music = crate::audio::PhoneSound::Music;
                        let pc = crate::audio::apply_iphone_volume_db(&app_events, db, music);
                        let pc = pc.map_or("unchanged".into(), |v| format!("{v:.0}"));
                        log_remote(&format!("phone volume {db:.1} dB, Windows volume to {pc}"), false);
                    }
                    Event::Remote(remote) => {
                        {
                            let mut current = REMOTE.lock().unwrap();
                            if !remote.is_closed() {
                                *current = Some(remote);
                            } else if current.as_ref() == Some(&remote) {
                                *current = None;
                            }
                        }
                        let state = remote_state();
                        log_remote(&format!("controls {state}"), false);
                        let _ = app_events.emit("airplay2://remote", state);
                    }
                    Event::SupportedCommands(commands) => {
                        *OFFERED.lock().unwrap() = Some(commands);
                        let state = remote_state();
                        log_remote(&format!("controls {state}"), false);
                        let _ = app_events.emit("airplay2://remote", state);
                    }
                    Event::Paused(paused) => {
                        log_remote(if paused { "phone paused" } else { "phone playing" }, false);
                        crate::audio::set_app_paused(paused);
                        let _ = app_events.emit(
                            "airplay2://paused",
                            json!({ "paused": paused }),
                        );
                        crate::nowplaying::airplay2_paused(&app_events, paused);
                    }
                    Event::UpNext(songs) => {
                        let sent = songs.iter().filter(|s| !s.cover.data.is_empty()).count();
                        let linked = songs.iter().filter(|s| !s.cover.url.is_empty()).count();
                        let line = format!(
                            "next songs: {}, covers sent {sent}, covers linked {linked}",
                            songs.len()
                        );
                        log_remote(&line, false);
                        set_up_next(&app_events, songs);
                    }
                    Event::Flushed => {
                        log_remote("phone moved or skipped", false);
                        let _ = app_events.emit("airplay2://flushed", json!({}));
                    }
                    Event::SessionEnded => {
                        announce(false);
                        set_up_next(&app_events, Vec::new());
                        *REMOTE.lock().unwrap() = None;
                        *OFFERED.lock().unwrap() = None;
                        let _ = app_events.emit("airplay2://remote", remote_state());
                        crate::audio::set_app_paused(false);
                        let _ = app_events.emit(
                            "airplay2://session",
                            json!({ "active": false }),
                        );
                        let _ = app_events.emit(
                            "airplay2://status",
                            json!({ "state": "ready" }),
                        );
                        crate::discovery::note_client_disconnected();
                        crate::discovery::emit_devices();
                        crate::nowplaying::airplay2_session_ended(&app_events);
                    }
                    _ => {}
                }
            }
        });

        // Run the receiver until shutdown signal
        let target_dev_clone = effective_target_device.clone();
        let sink_factory: SinkFactory = Arc::new(move |rate: u32, channels: u8| -> Box<dyn openairplay2::AudioSink> {
            let dev = target_dev_clone.as_deref();
            match WasapiSink::new(rate, channels, dev) {
                Ok(sink) => Box::new(sink),
                Err(e) => {
                    eprintln!("[airplay2] Failed to create WasapiSink: {e}");
                    struct NoopSink;
                    impl openairplay2::AudioSink for NoopSink {
                        fn write(&mut self, _pcm: &[i16]) {}
                        fn flush(&mut self) {}
                    }
                    Box::new(NoopSink)
                }
            }
        });

        let context = Arc::new(Context {
            config: config.clone(),
            identity,
            sink_factory,
            events: event_tx,
        });

        tokio::select! {
            res = serve(listener, context) => {
                if let Err(e) = res {
                    eprintln!("[airplay2] Receiver error: {e}");
                    let _ = app_clone.emit("airplay2://status", json!({ "state": "error", "detail": e.to_string() }));
                }
            }
            _ = &mut shutdown_rx => {
                eprintln!("[airplay2] Receiver shut down gracefully");
            }
        }

        // Cleanup mDNS and session state upon termination. Not if the receiver
        // was started again meanwhile: all of this belongs to the new one now,
        // and stop() has cleared up for this one.
        let _lock = START_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if RUN.load(Ordering::SeqCst) != this_run {
            return;
        }
        withdraw();
        let _ = SHUTDOWN_TX.lock().unwrap().take();
        LISTENER_ACTIVE.store(false, Ordering::SeqCst);
        RUNNING.store(false, Ordering::SeqCst);
        SHUTDOWN_NOTIFY.notify_waiters();
        let _ = app_clone.emit("airplay2://session", json!({ "active": false }));
        crate::discovery::note_client_disconnected();
        crate::discovery::emit_devices();
        crate::nowplaying::airplay2_session_ended(&app_clone);
    });

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_airplay2_receiver_build_and_txt_records() {
        let temp_dir = std::env::temp_dir().join(format!("mirr-test-{}", uuid::Uuid::new_v4()));
        let _ = std::fs::create_dir_all(&temp_dir);
        let id_path = temp_dir.join("id");

        let receiver = Receiver::builder()
            .name("Mirr Audio Test")
            .port(7000)
            .identity_path(&id_path)
            .advertise(false)
            .build()
            .expect("Receiver build should succeed");

        assert_eq!(receiver.config().name, "Mirr Audio Test");
        assert_eq!(receiver.config().port, 7000);

        let records = receiver.txt_records();
        let map: HashMap<String, String> = records
            .into_iter()
            .filter_map(|r| r.split_once('=').map(|(k, v)| (k.to_string(), v.to_string())))
            .collect();

        assert!(map.contains_key("deviceid"), "must contain deviceid");
        assert!(map.contains_key("features"), "must contain features");
        assert!(map.contains_key("flags"), "must contain flags");
        assert!(map.contains_key("model"), "must contain model");
        assert!(map.contains_key("pi"), "must contain pi");
        assert!(map.contains_key("pk"), "must contain pk");
        assert_eq!(map.get("vv").map(|s| s.as_str()), Some("2"));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn every_pc_has_ids_of_its_own() {
        let (a, b) = (Identity::generate().public_key(), Identity::generate().public_key());
        assert_eq!(own_ids(&a), own_ids(&a), "the same after a restart");
        assert_ne!(own_ids(&a).0, own_ids(&b).0);
        assert_ne!(own_ids(&a).1, own_ids(&b).1);
        let (mac, host) = own_ids(&[0xab; 32]);
        assert_eq!((mac, host.as_str()), ([0x02, 0xab, 0xab, 0xab, 0xab, 0xab], "mirr-abababababab.local."));
    }

    #[test]
    fn announces_every_address_this_pc_has() {
        let props = |state: &str| HashMap::from([("flags".to_string(), state.to_string())]);
        let mut service = Announced {
            name: "Mirr test Audio".into(),
            host: "mirr-abababababab.local.".into(),
            playing: false,
            idle_props: props("0x4"),
            playing_props: props("0x804"),
        };
        let info = service.info().unwrap();
        let mut told: Vec<_> = info.get_addresses().iter().map(|ip| ip.to_string()).collect();
        let mut real: Vec<_> = crate::network::addresses().iter().map(|ip| ip.to_string()).collect();
        told.sort();
        real.sort();
        assert_eq!(told, real);
        assert_eq!(info.get_property_val_str("flags"), Some("0x4"));
        assert_eq!(info.get_fullname(), format!("{}.{SERVICE_TYPE}", service.name), "what withdraw() takes back");
        service.playing = true;
        assert_eq!(service.info().unwrap().get_property_val_str("flags"), Some("0x804"));
    }

    #[test]
    fn test_db_to_pct_conversion() {
        fn db_to_pct(db: f32) -> f32 {
            if db <= -144.0 || db <= -30.0 {
                0.0
            } else {
                ((db + 30.0) / 30.0).clamp(0.0, 1.0)
            }
        }

        assert_eq!(db_to_pct(0.0), 1.0);
        assert_eq!(db_to_pct(-30.0), 0.0);
        assert_eq!(db_to_pct(-144.0), 0.0);
        assert!((db_to_pct(-15.0) - 0.5).abs() < 1e-4);
    }

    #[test]
    fn test_build_airplay2_config_preserves_transient_pairing_and_clears_hk_mfi() {
        let temp_dir = std::env::temp_dir().join(format!("mirr-cfg-test-{}", uuid::Uuid::new_v4()));
        let _ = std::fs::create_dir_all(&temp_dir);
        let id_path = temp_dir.join("id");
        let base = Receiver::builder()
            .name("Base")
            .port(7000)
            .identity_path(&id_path)
            .advertise(false)
            .build()
            .expect("base receiver");
        let atmos_caps = crate::audio::SpatialCapabilities {
            is_spatial_supported: true,
            is_dolby_atmos: true,
            max_channels: 8,
            spatial_technology: "Dolby Atmos".to_string(),
            active_format: "DolbyAtmosForSpeakers".to_string(),
        };
        let cfg = build_airplay2_config("Mirr (Dolby Atmos)", base.config(), &atmos_caps);
        assert_eq!(cfg.name, "Mirr (Dolby Atmos)");
        assert_eq!(cfg.model, "OpenAirPlay2,1");
        assert_eq!(cfg.features, 0x0001_8340_405F_CA00);
        assert_eq!(cfg.features & (1 << 46), 0, "Must not set HomeKit pairing bit 46");
        assert_eq!(cfg.features & (1 << 51), 0, "Must not set MFi bit 51");
        assert_eq!(cfg.features & (1 << 56), 0, "Must not set custom bit 56");
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_airplay2_receiver_http_info_end_to_end() {
        let temp_dir = std::env::temp_dir().join(format!("mirr-info-test-{}", uuid::Uuid::new_v4()));
        let _ = std::fs::create_dir_all(&temp_dir);
        let id_path = temp_dir.join("id");

        let base = Receiver::builder()
            .name("Mirr Atmos Test Info")
            .port(0)
            .identity_path(&id_path)
            .advertise(false)
            .build()
            .expect("base receiver");
        let identity = Identity::load_or_create(&id_path).expect("Identity create");
        let atmos_caps = crate::audio::SpatialCapabilities {
            is_spatial_supported: true,
            is_dolby_atmos: true,
            max_channels: 8,
            spatial_technology: "Dolby Atmos".to_string(),
            active_format: "DolbyAtmosForSpeakers".to_string(),
        };
        let config = build_airplay2_config("Mirr (Dolby Atmos)", base.config(), &atmos_caps);

        let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
        let (event_tx, _event_rx) = tokio::sync::mpsc::unbounded_channel();

        struct NoopSink;
        impl openairplay2::AudioSink for NoopSink {
            fn write(&mut self, _pcm: &[i16]) {}
            fn flush(&mut self) {}
        }

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind listener");
        let bound_port = listener.local_addr().unwrap().port();

        let context = Arc::new(Context {
            config: config.clone(),
            identity,
            sink_factory: Arc::new(|_, _| Box::new(NoopSink)),
            events: event_tx,
        });

        let task = tokio::spawn(async move {
            tokio::select! {
                res = serve(listener, context) => {
                    eprintln!("[test] receiver serve exited: {res:?}");
                }
                _ = shutdown_rx => {}
            }
        });

        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", bound_port)).await.expect("connect directly to receiver");
        stream.write_all(b"GET /info HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").await.expect("write request");

        let mut buf = vec![0u8; 4096];
        let n = stream.read(&mut buf).await.expect("read response");
        let resp_slice = &buf[..n];

        // Find boundary \r\n\r\n
        let header_end = resp_slice
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("HTTP headers delimiter not found");
        let headers = String::from_utf8_lossy(&resp_slice[..header_end]);
        assert!(headers.starts_with("HTTP/1.1 200 OK"), "Expected 200 OK, got: {headers}");
        assert!(headers.contains("application/x-apple-binary-plist"), "Expected binary plist content type");

        let body = &resp_slice[header_end + 4..];
        let plist_val = plist::Value::from_reader(std::io::Cursor::new(body))
            .expect("Failed to parse binary plist from /info body");
        let dict = plist_val.as_dictionary().expect("Expected plist dictionary");

        assert_eq!(dict.get("model").and_then(|v| v.as_string()), Some("OpenAirPlay2,1"));
        let features = dict.get("features").and_then(|v| v.as_unsigned_integer()).expect("features integer");
        assert_eq!(features, 0x0001_8340_405F_CA00);
        assert_eq!(features & (1 << 46), 0);
        assert_eq!(features & (1 << 51), 0);

        let _ = shutdown_tx.send(());
        let _ = task.await;
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_airplay2_ipv4_setup_phase1_and_phase2_succeeds() {
        let temp_dir = std::env::temp_dir().join(format!("mirr-setup-test-{}", uuid::Uuid::new_v4()));
        let _ = std::fs::create_dir_all(&temp_dir);
        let id_path = temp_dir.join("id");

        let base = Receiver::builder()
            .name("Mirr (Dolby Atmos)")
            .port(0)
            .identity_path(&id_path)
            .advertise(false)
            .build()
            .expect("base receiver");
        let identity = Identity::load_or_create(&id_path).expect("Identity create");
        let atmos_caps = crate::audio::SpatialCapabilities {
            is_spatial_supported: true,
            is_dolby_atmos: true,
            max_channels: 8,
            spatial_technology: "Dolby Atmos".to_string(),
            active_format: "DolbyAtmosForSpeakers".to_string(),
        };
        let config = build_airplay2_config("Mirr (Dolby Atmos)", base.config(), &atmos_caps);

        let std_listener = bind_airplay2_listener(0).expect("bind IPv4 listener");
        let bound_port = std_listener.local_addr().unwrap().port();
        let listener = tokio::net::TcpListener::from_std(std_listener).expect("tokio listener");

        let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
        let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();

        struct NoopSink;
        impl openairplay2::AudioSink for NoopSink {
            fn write(&mut self, _pcm: &[i16]) {}
            fn flush(&mut self) {}
        }

        let context = Arc::new(Context {
            config,
            identity,
            sink_factory: Arc::new(|_, _| Box::new(NoopSink)),
            events: event_tx,
        });

        let task = tokio::spawn(async move {
            tokio::select! {
                _ = serve(listener, context) => {}
                _ = shutdown_rx => {}
            }
        });

        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", bound_port))
            .await
            .expect("connect over IPv4");

        async fn read_rtsp_plain(stream: &mut tokio::net::TcpStream) -> (String, Vec<u8>) {
            let mut raw = Vec::new();
            let mut tmp = [0u8; 4096];
            loop {
                let n = stream.read(&mut tmp).await.expect("read");
                assert!(n > 0, "unexpected EOF reading plain RTSP response");
                raw.extend_from_slice(&tmp[..n]);
                if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    let hdr = String::from_utf8_lossy(&raw[..pos]).into_owned();
                    let cl = hdr
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            if k.trim().eq_ignore_ascii_case("Content-Length") {
                                v.trim().parse::<usize>().ok()
                            } else {
                                None
                            }
                        })
                        .unwrap_or(0);
                    let total = pos + 4 + cl;
                    while raw.len() < total {
                        let m = stream.read(&mut tmp).await.expect("read body");
                        assert!(m > 0, "unexpected EOF reading body");
                        raw.extend_from_slice(&tmp[..m]);
                    }
                    return (hdr, raw[pos + 4..total].to_vec());
                }
            }
        }

        // 1. Transient pair-setup M1 -> M2
        let mut m1 = openairplay2::tlv::Tlv::new();
        m1.put_u8(openairplay2::tlv::ty::STATE, 1)
            .put_u8(openairplay2::tlv::ty::METHOD, 0)
            .put_u8(openairplay2::tlv::ty::FLAGS, 0x10);
        let m1_body = m1.encode();
        let req1 = format!(
            "POST /pair-setup HTTP/1.1\r\nCSeq: 1\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\n\r\n",
            m1_body.len()
        );
        stream.write_all(req1.as_bytes()).await.unwrap();
        stream.write_all(&m1_body).await.unwrap();
        let (hdr1, body1) = read_rtsp_plain(&mut stream).await;
        assert!(hdr1.starts_with("HTTP/1.1 200 OK"), "M2 failed: {hdr1}");
        let m2 = openairplay2::tlv::Tlv::decode(&body1).unwrap();

        // 2. Transient pair-setup M3 -> M4
        let mut client = openairplay2::srp::SrpClient::new("3939");
        let proof = client.process(
            m2.get(openairplay2::tlv::ty::SALT).unwrap(),
            m2.get(openairplay2::tlv::ty::PUBLIC_KEY).unwrap(),
        );
        let mut m3 = openairplay2::tlv::Tlv::new();
        m3.put_u8(openairplay2::tlv::ty::STATE, 3)
            .put(openairplay2::tlv::ty::PUBLIC_KEY, client.public_a())
            .put(openairplay2::tlv::ty::PROOF, proof.to_vec());
        let m3_body = m3.encode();
        let req2 = format!(
            "POST /pair-setup HTTP/1.1\r\nCSeq: 2\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\n\r\n",
            m3_body.len()
        );
        stream.write_all(req2.as_bytes()).await.unwrap();
        stream.write_all(&m3_body).await.unwrap();
        let (hdr2, body2) = read_rtsp_plain(&mut stream).await;
        assert!(hdr2.starts_with("HTTP/1.1 200 OK"), "M4 failed: {hdr2}");
        let m4 = openairplay2::tlv::Tlv::decode(&body2).unwrap();
        assert!(client.verify_hamk(m4.get(openairplay2::tlv::ty::PROOF).unwrap(), &proof));

        let shared_secret = client.session_key().expect("shared secret");
        let (mut enc, mut dec) = openairplay2::cipher::sender_control_channel(shared_secret);

        async fn send_enc_rtsp(
            stream: &mut tokio::net::TcpStream,
            enc: &mut openairplay2::cipher::Encryptor,
            dec: &mut openairplay2::cipher::Decryptor,
            header_prefix: &str,
            body: &[u8],
        ) -> (String, Vec<u8>) {
            let mut req = header_prefix.as_bytes().to_vec();
            req.extend_from_slice(body);
            stream.write_all(&enc.encrypt(&req)).await.unwrap();

            let mut cipher_buf = Vec::new();
            let mut plain_buf = Vec::new();
            let mut tmp = [0u8; 4096];
            loop {
                let n = stream.read(&mut tmp).await.expect("read encrypted resp");
                assert!(n > 0, "EOF waiting for encrypted response");
                cipher_buf.extend_from_slice(&tmp[..n]);
                let (pt, used) = dec.decrypt_available(&cipher_buf).expect("decrypt failed");
                cipher_buf.drain(..used);
                plain_buf.extend_from_slice(&pt);
                if let Some(pos) = plain_buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let hdr = String::from_utf8_lossy(&plain_buf[..pos]).into_owned();
                    let cl = hdr
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            if k.trim().eq_ignore_ascii_case("Content-Length") {
                                v.trim().parse::<usize>().ok()
                            } else {
                                None
                            }
                        })
                        .unwrap_or(0);
                    if plain_buf.len() >= pos + 4 + cl {
                        return (hdr, plain_buf[pos + 4..pos + 4 + cl].to_vec());
                    }
                }
            }
        }

        // 3. Encrypted SETUP phase 1 (must succeed on Windows with native IPv4, NOT 10049!)
        let mut p1_dict = plist::Dictionary::new();
        p1_dict.insert("timingProtocol".into(), plist::Value::String("PTP".into()));
        let mut p1_body = Vec::new();
        plist::Value::Dictionary(p1_dict).to_writer_binary(&mut p1_body).unwrap();
        let p1_hdr_req = format!(
            "SETUP rtsp://127.0.0.1/session RTSP/1.0\r\nCSeq: 3\r\nContent-Type: application/x-apple-binary-plist\r\nContent-Length: {}\r\n\r\n",
            p1_body.len()
        );
        let (p1_hdr, p1_resp_body) = send_enc_rtsp(&mut stream, &mut enc, &mut dec, &p1_hdr_req, &p1_body).await;
        assert!(p1_hdr.starts_with("RTSP/1.0 200 OK"), "SETUP phase 1 failed: {p1_hdr}");
        let p1_plist = plist::Value::from_reader(std::io::Cursor::new(p1_resp_body)).unwrap();
        let p1_map = p1_plist.as_dictionary().unwrap();
        assert!(p1_map.get("eventPort").and_then(|v| v.as_unsigned_integer()).unwrap_or(0) > 0);
        let peer_addrs = p1_map
            .get("timingPeerInfo")
            .and_then(|v| v.as_dictionary())
            .and_then(|d| d.get("Addresses"))
            .and_then(|v| v.as_array())
            .unwrap();
        let addr_str = peer_addrs[0].as_string().unwrap();
        assert_eq!(addr_str, "127.0.0.1", "Expected pure IPv4 address, got {addr_str}");
        assert!(!addr_str.contains("::ffff:"));

        // 4. Encrypted SETUP phase 2 (buffered audio stream)
        let mut stream_dict = plist::Dictionary::new();
        stream_dict.insert("type".into(), plist::Value::Integer(103u64.into()));
        stream_dict.insert("audioFormat".into(), plist::Value::Integer(0x400000u64.into()));
        stream_dict.insert("shk".into(), plist::Value::Data(vec![7u8; 32]));
        let mut p2_dict = plist::Dictionary::new();
        p2_dict.insert("streams".into(), plist::Value::Array(vec![plist::Value::Dictionary(stream_dict)]));
        let mut p2_body = Vec::new();
        plist::Value::Dictionary(p2_dict).to_writer_binary(&mut p2_body).unwrap();
        let p2_hdr_req = format!(
            "SETUP rtsp://127.0.0.1/session RTSP/1.0\r\nCSeq: 4\r\nContent-Type: application/x-apple-binary-plist\r\nContent-Length: {}\r\n\r\n",
            p2_body.len()
        );
        let (p2_hdr, p2_resp_body) = send_enc_rtsp(&mut stream, &mut enc, &mut dec, &p2_hdr_req, &p2_body).await;
        assert!(p2_hdr.starts_with("RTSP/1.0 200 OK"), "SETUP phase 2 failed: {p2_hdr}");
        let p2_plist = plist::Value::from_reader(std::io::Cursor::new(p2_resp_body)).unwrap();
        let streams = p2_plist.as_dictionary().unwrap().get("streams").unwrap().as_array().unwrap();
        let s0 = streams[0].as_dictionary().unwrap();
        assert!(s0.get("dataPort").and_then(|v| v.as_unsigned_integer()).unwrap_or(0) > 0);
        assert!(s0.get("controlPort").and_then(|v| v.as_unsigned_integer()).unwrap_or(0) > 0);

        let started = event_rx.recv().await.expect("SessionStarted event");
        assert!(matches!(started, Event::SessionStarted { .. }), "Expected SessionStarted, got {started:?}");

        drop(stream);
        let _ = shutdown_tx.send(());
        let _ = task.await;
        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}


