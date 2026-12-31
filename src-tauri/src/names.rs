//! Two PCs with the same name on one network: phones show only one of them, or
//! mix them up. The PC that notices adds its own name to Mirr's.

use tauri::{AppHandle, Emitter};

use crate::{airplay2, discovery, engines, localsend, nowplaying};

/// The settings window takes names up to this long.
const LONGEST: usize = 32;

/// `name` with the PC's name after it, so that no other device has it.
fn distinct(name: &str, pc: &str, taken: impl Fn(&str) -> bool) -> String {
    let base = name.strip_suffix(format!(" ({pc})").as_str()).unwrap_or(name);
    let with = |mark: String| {
        let mark = format!(" ({mark})");
        let room = LONGEST.saturating_sub(mark.chars().count()).max(1);
        let base: String = base.chars().take(room).collect();
        format!("{}{mark}", base.trim_end())
    };
    std::iter::once(with(pc.to_string()))
        .chain((2..).map(|n| with(format!("{pc} {n}"))))
        .find(|new| new != name && !taken(new))
        .unwrap()
}

fn in_use() -> bool {
    #[cfg(windows)]
    if crate::embed::mirror_active() {
        return true;
    }
    nowplaying::is_active() || engines::receiver_state()["state"] == "connecting"
}

/// If another device already has this PC's name, take a new one, keep it, and
/// announce it. Never while a phone is connected: that would throw it out.
pub fn avoid_clash(app: &AppHandle) {
    let mut cfg = engines::get_config();
    if !discovery::name_taken(&cfg.broadcast_name) || in_use() {
        return;
    }
    let was = cfg.broadcast_name.clone();
    let pc = std::env::var("COMPUTERNAME").ok().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| "PC".into());
    cfg.broadcast_name = distinct(&was, pc.trim(), discovery::name_taken);
    let cfg = engines::set_config(cfg);
    println!("[names] another device is called {was:?}: this one is now {:?}", cfg.broadcast_name);
    localsend::set_custom_alias(Some(cfg.broadcast_name.clone()));
    let _ = app.emit("settings://changed", &cfg);
    let _ = app.emit("airplay://renamed", serde_json::json!({ "was": was, "name": cfg.broadcast_name }));
    // Only what is running: a receiver that the user stopped stays stopped.
    let _ = engines::restart_airplay_receiver(app);
    if airplay2::is_running() {
        airplay2::stop(Some(app));
        if let Err(e) = airplay2::start(app.clone()) {
            let _ = app.emit("airplay2://status", serde_json::json!({ "state": "error", "detail": e.to_string() }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_that_is_taken_gets_the_pcs_name() {
        let free = |_: &str| false;
        assert_eq!(distinct("Mirr", "OMEN", free), "Mirr (OMEN)");
        assert_eq!(distinct("Living room", "DESKTOP-4F7K2QL", free), "Living room (DESKTOP-4F7K2QL)");
        // two PCs with the same Windows name too
        assert_eq!(distinct("Mirr (OMEN)", "OMEN", |n| n == "Mirr (OMEN)"), "Mirr (OMEN 2)");
        assert_eq!(distinct("Mirr", "OMEN", |n| n == "Mirr (OMEN)"), "Mirr (OMEN 2)");
        // it has to fit
        let long = distinct("Çok uzun bir isim, otuz iki harf", "DESKTOP-4F7K2QL", free);
        assert_eq!(long, "Çok uzun bir i (DESKTOP-4F7K2QL)");
        assert_eq!(long.chars().count(), LONGEST);
    }
}
