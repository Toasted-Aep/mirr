# Mirr

Windows 11 wireless hub for AirPlay screen mirroring, lossless AirPlay 2 / Dolby Atmos audio, outbound casting, and LocalSend — built with Rust and Tauri 2.

## Features

- **AirPlay screen mirroring** — UxPlay/GStreamer runs as a hidden sidecar (`CREATE_NO_WINDOW`) on port `7100` and docks directly inside the app window (`SetParent` + rounded GDI region), with Theater and PiP modes.
- **AirPlay 2 lossless & spatial audio** — Embedded pure-Rust `openairplay2` receiver on port `7000` with direct WASAPI output, Dolby Atmos / Spatial Audio support, Now Playing metadata/artwork, and per-app volume control.
- **Outbound casting (AirCast)** — Captures Windows audio via WASAPI loopback and streams to Google Cast (`rust_cast`), AirPlay, and UPnP/DLNA targets.
- **LocalSend v2** — Native Rust UDP multicast discovery (`224.0.0.167:53317`) and HTTP file transfer (`:53317`). Received files save to `%USERPROFILE%\Downloads\Mirr`.
- **Android mirroring** — Optional 60 fps USB/wireless mirroring via `scrcpy`.
- **System tray & persisted settings** — Configurable close behavior (hide to tray, minimize, or quit), saved to `%LOCALAPPDATA%\Mirr\settings.json`.

## Requirements

- Windows 11 (WebView2 preinstalled)
- [UxPlay](https://github.com/FDH2/UxPlay): `winget install --id leapbtw.uxplay -e` (auto-detected in `C:\Program Files (x86)\uxplay-windows`, or place `uxplay.exe` in `src-tauri/engines/`)
- Allow Mirr and UxPlay through Windows Firewall on private networks (TCP/UDP + mDNS)

## Run & build

Prerequisites: [Rust](https://rustup.rs), MSVC C++ Build Tools, Node.js.

```powershell
# UI only in browser (demo mode, no build step)
cd mirr
python -m http.server 8777 --bind 127.0.0.1 --directory src

# Native Tauri app
npm install
npm run dev       # dev build
npm run build     # .msi / .exe installer

# Standalone release binary -> src-tauri/target/release/mirr.exe
cd src-tauri
cargo build --release
```

`scripts/setup-windows.ps1` automates toolchain setup. `src-tauri/build.rs` watches `../src` so frontend edits trigger a fresh embed on rebuild.

## Layout

```text
mirr/
  src/                   Static frontend (index.html, styles.css, app.js)
  src-tauri/
    Cargo.toml
    tauri.conf.json      Frameless window & bundle config
    src/
      lib.rs             Tauri commands, tray icon, lifecycle & settings
      engines.rs         UxPlay supervisor, config persistence
      embed.rs           Win32 video-window docking
      audio.rs           Per-app WASAPI volume & Spatial/Dolby Atmos probe
      airplay2/          Embedded openairplay2 receiver & WASAPI sink
      aircast/           Google Cast, AirConnect, DIAL/DLNA, loopback, scrcpy
      discovery.rs       mDNS device browser
      localsend.rs       LocalSend v2 multicast + HTTP server
      nowplaying.rs      Now Playing metadata/artwork bridge
      dacp.rs            AirPlay 1 remote playback controls
  tests/frontend/        Node.js frontend test suite
  scripts/setup-windows.ps1
```

## Tests

```powershell
cd mirr
node --test tests\frontend\*.test.js
cargo test -j 2 --manifest-path src-tauri\Cargo.toml
```

## License

Mirr is MIT-licensed. UxPlay and GStreamer are GPL and run as separate, unmodified sidecar processes.
