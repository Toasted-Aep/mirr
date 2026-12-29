//! Main-window behaviour for the "just the screen" interface.
//!
//! Mirr has one small window that is only as big as what it is showing: a
//! waiting card, the phone's screen, or the song that is playing. The frontend
//! decides which; this module sizes the window, shows native menus and answers
//! the pointer questions the page can't, because the mirror video is another
//! process's window lying on top of the page.

use tauri::menu::{CheckMenuItemBuilder, IsMenuItem, MenuBuilder, MenuItemBuilder, PredefinedMenuItem, Submenu, SubmenuBuilder};
use tauri::{AppHandle, LogicalPosition, LogicalSize, Manager, PhysicalPosition, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

/// Every menu id the page creates carries this prefix, so tray ids never mix in.
pub const MENU_PREFIX: &str = "ui:";
/// Shortest side the video may shrink to; the top strip needs this width.
const MIN_VIDEO_WIDTH: f64 = 264.0;

fn main_window(app: &AppHandle) -> Result<WebviewWindow, String> {
    app.get_webview_window("main").ok_or_else(|| "main window not found".to_string())
}

/// Window size (logical px) that fits a `vw` x `vh` picture under a `strip`-high
/// bar: `long_side` for the longer edge, never larger than the work area, and
/// always in the picture's own proportions.
pub fn video_window_size(vw: f64, vh: f64, long_side: f64, strip: f64, max_w: f64, max_h: f64) -> (f64, f64) {
    let (vw, vh) = if vw > 0.0 && vh > 0.0 { (vw, vh) } else { (9.0, 19.5) };
    let mut k = long_side.max(320.0) / vw.max(vh);
    if vw * k < MIN_VIDEO_WIDTH {
        k = MIN_VIDEO_WIDTH / vw;
    }
    k = k.min(max_w / vw).min((max_h - strip) / vh);
    ((vw * k).round(), (vh * k + strip).round())
}

/// Resize around the window's top centre, then pull it back inside the screen.
fn reshape(win: &WebviewWindow, w: f64, h: f64, min_w: f64, min_h: f64) -> Result<(), String> {
    let err = |e: tauri::Error| e.to_string();
    let scale = win.scale_factor().map_err(err)?;
    let old_pos = win.outer_position().map_err(err)?.to_logical::<f64>(scale);
    let old_size = win.inner_size().map_err(err)?.to_logical::<f64>(scale);
    win.set_min_size(Some(LogicalSize::new(min_w.min(w), min_h.min(h)))).map_err(err)?;
    win.set_size(LogicalSize::new(w, h)).map_err(err)?;
    let mut x = old_pos.x + (old_size.width - w) / 2.0;
    let mut y = old_pos.y;
    if let Ok(Some(m)) = win.current_monitor() {
        let a = m.work_area();
        let (ax, ay) = (f64::from(a.position.x) / scale, f64::from(a.position.y) / scale);
        let (aw, ah) = (f64::from(a.size.width) / scale, f64::from(a.size.height) / scale);
        x = x.min(ax + aw - w).max(ax);
        y = y.min(ay + ah - h).max(ay);
    }
    win.set_position(LogicalPosition::new(x, y)).map_err(err)
}

/// Give the window a fixed-content size (waiting card, song).
#[tauri::command(async)]
pub fn set_window_shape(app: AppHandle, w: f64, h: f64, min_w: f64, min_h: f64) -> Result<(), String> {
    let win = main_window(&app)?;
    if win.is_maximized().unwrap_or(false) {
        let _ = win.unmaximize();
    }
    reshape(&win, w, h, min_w, min_h)
}

/// Give the window the picture's proportions and return the size it got.
/// A window that fills the screen keeps its size. Returns nothing, and does
/// nothing, while the user is still dragging an edge.
#[tauri::command(async)]
pub fn fit_video(app: AppHandle, vw: f64, vh: f64, long_side: f64, strip: f64) -> Result<Option<(f64, f64)>, String> {
    let win = main_window(&app)?;
    let scale = win.scale_factor().map_err(|e| e.to_string())?;
    if win.is_fullscreen().unwrap_or(false) || win.is_maximized().unwrap_or(false) {
        let s = win.inner_size().map_err(|e| e.to_string())?.to_logical::<f64>(scale);
        return Ok(Some((s.width, s.height)));
    }
    if mouse_down() {
        return Ok(None);
    }
    let (max_w, max_h) = match win.current_monitor() {
        Ok(Some(m)) => {
            let a = m.work_area();
            (f64::from(a.size.width) / scale - 24.0, f64::from(a.size.height) / scale - 24.0)
        }
        _ => (1200.0, 760.0),
    };
    let (w, h) = video_window_size(vw, vh, long_side, strip, max_w, max_h);
    let min_h = strip + MIN_VIDEO_WIDTH * vh.max(1.0) / vw.max(1.0);
    reshape(&win, w, h, MIN_VIDEO_WIDTH, min_h)?;
    Ok(Some((w, h)))
}

/// A phone connected: put the window in front. Returns whether it was hidden in
/// the tray, so it can go back there when the phone stops.
#[tauri::command(async)]
pub fn bring_forward(app: AppHandle) -> Result<bool, String> {
    let win = main_window(&app)?;
    let hidden = !win.is_visible().unwrap_or(true);
    let _ = win.show();
    let _ = win.unminimize();
    let _ = win.set_focus();
    Ok(hidden)
}

/// How a second start reaches the Mirr that is already running.
#[cfg(windows)]
pub struct ShowRequests(windows::Win32::Foundation::HANDLE);
#[cfg(windows)]
unsafe impl Send for ShowRequests {}

/// Mirr runs once per user: closing the window only hides it by the clock, so a
/// second start is someone looking for it. `None` when another copy is running;
/// that one has then been asked to show its window. An offline copy, which is
/// for trying the interface out, may run beside the real one.
#[cfg(windows)]
pub fn first_copy(offline: bool) -> Option<ShowRequests> {
    use windows::core::w;
    claim(if offline { w!("Local\\app.mirr.bridge.show.offline") } else { w!("Local\\app.mirr.bridge.show") })
}

#[cfg(windows)]
fn claim(name: windows::core::PCWSTR) -> Option<ShowRequests> {
    use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
    use windows::Win32::System::Threading::{CreateEventW, SetEvent};
    use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};
    unsafe {
        // Without the event Mirr still runs, only unguarded.
        let Ok(event) = CreateEventW(None, false, false, name) else {
            return Some(ShowRequests(HANDLE::default()));
        };
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            let _ = SetEvent(event);
            return None;
        }
        Some(ShowRequests(event))
    }
}

#[cfg(windows)]
impl ShowRequests {
    pub fn answer(self, app: AppHandle) {
        use windows::Win32::Foundation::WAIT_OBJECT_0;
        use windows::Win32::System::Threading::{WaitForSingleObject, INFINITE};
        std::thread::spawn(move || {
            let requests = self;
            while unsafe { WaitForSingleObject(requests.0, INFINITE) } == WAIT_OBJECT_0 {
                let _ = bring_forward(app.clone());
            }
        });
    }
}

#[tauri::command(async)]
pub fn hide_window(app: AppHandle) -> Result<(), String> {
    main_window(&app)?.hide().map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn set_fullscreen(app: AppHandle, on: bool) -> Result<(), String> {
    main_window(&app)?.set_fullscreen(on).map_err(|e| e.to_string())
}

/// Where the pointer is inside the window, and whether Esc is down while Mirr is
/// in front. In full screen the video covers the page and swallows both.
#[tauri::command(async)]
pub fn fullscreen_probe(app: AppHandle) -> serde_json::Value {
    let Ok(win) = main_window(&app) else {
        return serde_json::json!({ "y": -1, "esc": false });
    };
    let scale = win.scale_factor().unwrap_or(1.0);
    let origin = win.inner_position().unwrap_or(PhysicalPosition::new(0, 0));
    let size = win.inner_size().unwrap_or_default();
    let y = match app.cursor_position() {
        Ok(p) => {
            let (cx, cy) = (p.x - f64::from(origin.x), p.y - f64::from(origin.y));
            if cx >= 0.0 && cx < f64::from(size.width) && cy < f64::from(size.height) {
                cy / scale
            } else {
                -1.0
            }
        }
        Err(_) => -1.0,
    };
    serde_json::json!({ "y": y, "esc": esc_down(&win) })
}

#[cfg(windows)]
fn key_down(vk: i32) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    unsafe { (GetAsyncKeyState(vk) as u16) & 0x8000 != 0 }
}

#[cfg(windows)]
fn mouse_down() -> bool {
    key_down(0x01)
}

#[cfg(windows)]
fn esc_down(win: &WebviewWindow) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    let front = unsafe { GetForegroundWindow() }.0 as isize;
    key_down(0x1B) && win.hwnd().map(|h| h.0 as isize == front).unwrap_or(false)
}

#[cfg(not(windows))]
fn mouse_down() -> bool {
    false
}

#[cfg(not(windows))]
fn esc_down(_win: &WebviewWindow) -> bool {
    false
}

/// One line of a menu, as the page describes it. No `id` and no `items` makes a
/// separator; `items` makes a submenu.
#[derive(serde::Deserialize, Debug, Clone, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct MenuEntry {
    pub id: Option<String>,
    pub label: String,
    pub checked: Option<bool>,
    pub disabled: bool,
    pub items: Option<Vec<MenuEntry>>,
}

/// "&" marks a shortcut letter in Windows menus, so a device called "Ann & Co"
/// has to be escaped to keep its name.
pub fn menu_label(s: &str) -> String {
    s.replace('&', "&&")
}

fn build_item(app: &AppHandle, e: &MenuEntry) -> tauri::Result<Box<dyn IsMenuItem<tauri::Wry>>> {
    let label = menu_label(&e.label);
    if let Some(items) = &e.items {
        let sub: Submenu<tauri::Wry> = SubmenuBuilder::new(app, label).enabled(!e.disabled).build()?;
        for item in items {
            sub.append(build_item(app, item)?.as_ref())?;
        }
        return Ok(Box::new(sub));
    }
    let Some(id) = &e.id else {
        return Ok(Box::new(PredefinedMenuItem::separator(app)?));
    };
    let id = format!("{MENU_PREFIX}{id}");
    if let Some(checked) = e.checked {
        return Ok(Box::new(CheckMenuItemBuilder::with_id(id, label).checked(checked).enabled(!e.disabled).build(app)?));
    }
    Ok(Box::new(MenuItemBuilder::with_id(id, label).enabled(!e.disabled).build(app)?))
}

/// Show a real Windows menu. It has to be native: the mirror video would cover
/// anything the page draws below the strip. The pick comes back as `menu://pick`.
#[tauri::command(async)]
pub fn popup_menu(app: AppHandle, items: Vec<MenuEntry>, x: f64, y: f64) -> Result<(), String> {
    let win = main_window(&app)?;
    let menu = MenuBuilder::new(&app).build().map_err(|e| e.to_string())?;
    for e in &items {
        let item = build_item(&app, e).map_err(|e| e.to_string())?;
        menu.append(item.as_ref()).map_err(|e| e.to_string())?;
    }
    win.popup_menu_at(&menu, LogicalPosition::new(x, y)).map_err(|e| e.to_string())
}

/// Settings live in a small window of their own, so mirroring carries on.
#[tauri::command(async)]
pub fn open_settings(app: AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("settings") {
        let _ = win.unminimize();
        let _ = win.show();
        return win.set_focus().map_err(|e| e.to_string());
    }
    WebviewWindowBuilder::new(&app, "settings", WebviewUrl::App("settings.html".into()))
        .title("Mirr settings")
        .inner_size(440.0, 600.0)
        .min_inner_size(360.0, 360.0)
        .maximizable(false)
        .center()
        .build()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// The user's Windows accent colour as `#rrggbb`.
#[tauri::command]
pub fn accent_color() -> Option<String> {
    #[cfg(windows)]
    {
        use windows::core::w;
        use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
        let mut value = 0u32;
        let mut len = 4u32;
        let ok = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!(r"Software\Microsoft\Windows\DWM"),
                w!("AccentColor"),
                RRF_RT_REG_DWORD,
                None,
                Some(&mut value as *mut u32 as *mut _),
                Some(&mut len),
            )
        };
        return ok.is_ok().then(|| abgr_to_hex(value));
    }
    #[cfg(not(windows))]
    None
}

/// Windows stores the accent as 0xAABBGGRR.
pub fn abgr_to_hex(v: u32) -> String {
    format!("#{:02x}{:02x}{:02x}", v & 0xFF, (v >> 8) & 0xFF, (v >> 16) & 0xFF)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn a_second_copy_steps_aside() {
        let name = windows::core::w!("Local\\app.mirr.bridge.test");
        let first = claim(name).expect("nothing else holds it");
        assert!(claim(name).is_none());
        // the first one got the wish to show itself
        let got = unsafe { windows::Win32::System::Threading::WaitForSingleObject(first.0, 0) };
        assert_eq!(got, windows::Win32::Foundation::WAIT_OBJECT_0);
    }

    #[test]
    fn portrait_phone_keeps_its_shape() {
        let (w, h) = video_window_size(1180.0, 2556.0, 700.0, 40.0, 1400.0, 830.0);
        assert_eq!(h, 740.0);
        assert!((w / (h - 40.0) - 1180.0 / 2556.0).abs() < 0.005);
    }

    #[test]
    fn landscape_is_limited_by_the_screen() {
        let (w, h) = video_window_size(2556.0, 1180.0, 4000.0, 40.0, 1400.0, 830.0);
        assert_eq!(w, 1400.0);
        assert!(h <= 830.0);
        assert!((w / (h - 40.0) - 2556.0 / 1180.0).abs() < 0.01);
    }

    #[test]
    fn strip_always_fits() {
        let (w, _) = video_window_size(9.0, 19.5, 100.0, 40.0, 1400.0, 830.0);
        assert_eq!(w, MIN_VIDEO_WIDTH);
    }

    #[test]
    fn unknown_size_falls_back_to_a_phone() {
        let (w, h) = video_window_size(0.0, 0.0, 700.0, 40.0, 1400.0, 830.0);
        assert!(w < h);
    }

    #[test]
    fn accent_and_labels() {
        assert_eq!(abgr_to_hex(0xFFE8_4A12), "#124ae8");
        assert_eq!(menu_label("Ann & Co"), "Ann && Co");
    }
}
