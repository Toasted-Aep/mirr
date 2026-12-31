//! Main-window behaviour for the "just the screen" interface.
//!
//! Mirr has one small window that is only as big as what it is showing: a
//! waiting card, the phone's screen, or the song that is playing. The frontend
//! decides which; this module sizes the window, opens the menu's and answers
//! the pointer questions the page can't, because the mirror video is another
//! process's window lying on top of the page.

use std::sync::Mutex;
use tauri::{AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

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
    key_down(0x1B) && in_front(win)
}

#[cfg(windows)]
fn in_front(win: &WebviewWindow) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    let front = unsafe { GetForegroundWindow() }.0 as isize;
    win.hwnd().map(|h| h.0 as isize == front).unwrap_or(false)
}

#[cfg(not(windows))]
fn in_front(win: &WebviewWindow) -> bool {
    win.is_focused().unwrap_or(false)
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
#[derive(serde::Deserialize, serde::Serialize, Debug, Clone, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct MenuEntry {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked: Option<bool>,
    pub disabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<MenuEntry>>,
}

/// A menu that was asked for: its lines, and where its corner goes in the work
/// area of the screen, whose size comes with it (logical px).
#[derive(serde::Serialize, Debug, Clone)]
pub struct MenuRequest {
    items: Vec<MenuEntry>,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

/// The work area the menu opens on: its corner in physical px, and its scale.
#[derive(Debug, Clone, Copy)]
struct MenuArea {
    x: f64,
    y: f64,
    scale: f64,
}

static MENU_REQUEST: Mutex<Option<MenuRequest>> = Mutex::new(None);
static MENU_AREA: Mutex<MenuArea> = Mutex::new(MenuArea { x: 0.0, y: 0.0, scale: 1.0 });

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The menu's own window, made hidden on first use. The main window can't show
/// the menu itself: the mirror video would cover it, and the window may be
/// smaller. It belongs to the main window, so it always lies above it.
fn menu_window(app: &AppHandle) -> Result<WebviewWindow, String> {
    if let Some(win) = app.get_webview_window("menu") {
        return Ok(win);
    }
    let main = main_window(app)?;
    WebviewWindowBuilder::new(app, "menu", WebviewUrl::App("menu.html".into()))
        .title("Mirr menu")
        .owner(&main)
        .map_err(|e| e.to_string())?
        .inner_size(10.0, 10.0)
        .visible(false)
        .focused(false)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .resizable(false)
        .skip_taskbar(true)
        .always_on_top(true)
        .build()
        .map_err(|e| e.to_string())
}

/// Make the menu's window ahead of time, so that the first menu is quick too.
#[tauri::command(async)]
pub fn prepare_menu(app: AppHandle) -> Result<(), String> {
    menu_window(&app).map(|_| ())
}

/// Open the menu at a point of the main window. The menu's page fetches the
/// lines, and the pick comes back to the main window as `menu://pick`.
#[tauri::command(async)]
pub fn popup_menu(app: AppHandle, items: Vec<MenuEntry>, x: f64, y: f64) -> Result<(), String> {
    let err = |e: tauri::Error| e.to_string();
    let win = main_window(&app)?;
    let scale = win.scale_factor().map_err(err)?;
    let origin = win.inner_position().map_err(err)?;
    let (px, py) = (f64::from(origin.x) + x * scale, f64::from(origin.y) + y * scale);
    let monitor = match app.monitor_from_point(px, py) {
        Ok(Some(m)) => m,
        _ => win.current_monitor().map_err(err)?.ok_or("no screen found")?,
    };
    let (area, scale) = (monitor.work_area(), monitor.scale_factor());
    let (ax, ay) = (f64::from(area.position.x), f64::from(area.position.y));
    *lock(&MENU_AREA) = MenuArea { x: ax, y: ay, scale };
    *lock(&MENU_REQUEST) = Some(MenuRequest {
        items,
        x: (px - ax) / scale,
        y: (py - ay) / scale,
        width: f64::from(area.size.width) / scale,
        height: f64::from(area.size.height) / scale,
    });
    menu_window(&app)?;
    app.emit_to("menu", "menu://open", ()).map_err(err)
}

/// The menu that was asked for, once.
#[tauri::command]
pub fn menu_request() -> Option<MenuRequest> {
    lock(&MENU_REQUEST).take()
}

/// Put the still hidden menu window over a part of the work area, and return a
/// picture (BMP) of what is there now, for the glass to bend.
#[tauri::command(async)]
pub fn place_menu(app: AppHandle, x: f64, y: f64, w: f64, h: f64) -> Result<tauri::ipc::Response, String> {
    let err = |e: tauri::Error| e.to_string();
    let win = menu_window(&app)?;
    let area = *lock(&MENU_AREA);
    let at = PhysicalPosition::new((area.x + x * area.scale).round() as i32, (area.y + y * area.scale).round() as i32);
    let size = PhysicalSize::new((w * area.scale).round().max(1.0) as u32, (h * area.scale).round().max(1.0) as u32);
    let shot = screen_picture(at.x, at.y, size.width as i32, size.height as i32).unwrap_or_default();
    win.set_position(at).map_err(err)?;
    win.set_size(size).map_err(err)?;
    // moving to a screen with another scale can change the size on the way
    win.set_position(at).map_err(err)?;
    Ok(tauri::ipc::Response::new(shot))
}

#[tauri::command(async)]
pub fn show_menu(app: AppHandle) -> Result<(), String> {
    let win = menu_window(&app)?;
    win.show().map_err(|e| e.to_string())?;
    let focused = win.set_focus().map_err(|e| e.to_string());
    // if Windows didn't let it come forward, no loss of focus would ever close it
    std::thread::sleep(std::time::Duration::from_millis(250));
    menu_left(&app);
    focused
}

#[tauri::command(async)]
pub fn menu_pick(app: AppHandle, id: String) -> Result<(), String> {
    app.emit_to("main", "menu://pick", id).map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn hide_menu(app: AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("menu") {
        win.hide().map_err(|e| e.to_string())?;
    }
    close_menu(&app)
}

/// Tell both windows that the menu is over; its page fades and hides it.
pub fn close_menu(app: &AppHandle) -> Result<(), String> {
    app.emit("menu://closed", ()).map_err(|e| e.to_string())
}

/// Close the menu when another window is in front of it now: a click outside,
/// Alt+Tab, the Windows key.
pub fn menu_left(app: &AppHandle) {
    let Some(win) = app.get_webview_window("menu") else { return };
    if win.is_visible().unwrap_or(false) && !in_front(&win) {
        let _ = close_menu(app);
    }
}

/// A picture of a part of the screen as a BMP file, or nothing.
#[cfg(windows)]
fn screen_picture(x: i32, y: i32, w: i32, h: i32) -> Option<Vec<u8>> {
    use windows::Win32::Graphics::Gdi::*;
    if w <= 0 || h <= 0 || w > 8192 || h > 8192 {
        return None;
    }
    let info = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w,
        biHeight: -h, // first row on top
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        ..Default::default()
    };
    let mut pixels = vec![0u8; w as usize * h as usize * 4];
    let copied = unsafe {
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, w, h);
        let before = SelectObject(memory, bitmap.into());
        let drawn = BitBlt(memory, 0, 0, w, h, Some(screen), x, y, SRCCOPY).is_ok();
        SelectObject(memory, before);
        let mut head = BITMAPINFO { bmiHeader: info, ..Default::default() };
        let rows = GetDIBits(memory, bitmap, 0, h as u32, Some(pixels.as_mut_ptr().cast()), &mut head, DIB_RGB_COLORS);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        drawn && rows == h
    };
    copied.then(|| bmp(w, h, &pixels))
}

#[cfg(not(windows))]
fn screen_picture(_x: i32, _y: i32, _w: i32, _h: i32) -> Option<Vec<u8>> {
    None
}

/// Rows of BGRX pixels, the top one first, as a BMP file.
fn bmp(w: i32, h: i32, pixels: &[u8]) -> Vec<u8> {
    const HEAD: u32 = 14 + 40;
    let mut out = Vec::with_capacity(HEAD as usize + pixels.len());
    out.extend_from_slice(b"BM");
    for v in [HEAD + pixels.len() as u32, 0, HEAD, 40, w as u32, (-h) as u32] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    for v in [0, pixels.len() as u32, 0, 0, 0, 0] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(pixels);
    out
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
    fn accent_as_hex() {
        assert_eq!(abgr_to_hex(0xFFE8_4A12), "#124ae8");
    }

    #[test]
    fn a_menu_line_says_only_what_it_is() {
        let line = serde_json::to_value(MenuEntry { id: Some("a".into()), label: "Ann & Co".into(), ..Default::default() }).unwrap();
        assert_eq!(line, serde_json::json!({ "id": "a", "label": "Ann & Co", "disabled": false }));
    }

    #[test]
    fn picture_is_a_bmp() {
        let b = bmp(2, 1, &[1, 2, 3, 0, 4, 5, 6, 0]);
        assert_eq!((&b[..2], b.len()), (&b"BM"[..], 62));
        assert_eq!(i32::from_le_bytes(b[22..26].try_into().unwrap()), -1);
        assert_eq!(b[54..], [1, 2, 3, 0, 4, 5, 6, 0]);
    }
}
