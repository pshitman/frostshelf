//! Desktop clock: a glass card that sits behind all windows. Drag it anywhere.
use crate::{config, menu, render::Canvas, scale, shell::w};
use std::{cell::RefCell, mem, ptr::{null, null_mut}, sync::atomic::{AtomicBool, AtomicIsize, Ordering::SeqCst}};
use windows_sys::Win32::{Foundation::*, Globalization::*, Graphics::Gdi::*, System::{LibraryLoader::GetModuleHandleW, Registry::*},
    UI::{Controls::Dialogs::*, WindowsAndMessaging::*}};

static WINDOW: AtomicIsize = AtomicIsize::new(0);
/// Only after a double-click can the clock be dragged.
static RAISING: AtomicBool = AtomicBool::new(false);
static MOVING: AtomicBool = AtomicBool::new(false);
const FONTS: [&str; 8] = ["Segoe UI", "Segoe UI Light", "Bahnschrift", "Consolas", "Georgia", "Impact", "Tahoma", "Segoe Script"];
fn font() -> String { std::fs::read_to_string(file("clock-font.txt")).ok().filter(|f| !f.is_empty()).unwrap_or_else(|| "Segoe UI Light".into()) }
thread_local!(static SHOWN: RefCell<String> = RefCell::default());

pub fn enabled() -> bool { WINDOW.load(SeqCst) != 0 }

fn file(name: &str) -> std::path::PathBuf { config().with_file_name(name) }
fn save(name: &str, text: &str) {
    if let Some(dir) = file(name).parent() { let _ = std::fs::create_dir_all(dir); }
    let _ = std::fs::write(file(name), text);
}

unsafe fn now() -> (Vec<u16>, Vec<u16>) {
    let (mut time, mut date) = (vec![0u16; 64], vec![0u16; 96]);
    GetTimeFormatW(LOCALE_USER_DEFAULT, TIME_NOSECONDS, null(), null(), time.as_mut_ptr(), 64);
    GetDateFormatW(LOCALE_USER_DEFAULT, DATE_LONGDATE, null(), null(), date.as_mut_ptr(), 96);
    (time, date)
}

/// Empty, "color:rrggbb" or "image:<path>".
fn chosen() -> String { std::fs::read_to_string(file("clock-background.txt")).unwrap_or_default() }

/// Dark text on light colours, white otherwise.
fn ink() -> u32 {
    let light = chosen().strip_prefix("color:").and_then(|v| u32::from_str_radix(v, 16).ok())
        .is_some_and(|c| (21 * ((c >> 16) & 255) + 72 * ((c >> 8) & 255) + 7 * (c & 255)) / 100 > 160);
    if light { 0x00202020 } else { 0x00ffffff }
}

type Photo = Option<(String, Option<(i32, i32, Vec<u32>)>)>;
thread_local!(static PHOTO: RefCell<Photo> = RefCell::default());

unsafe fn background(c: &Canvas, radius: f32) {
    let value = chosen();
    let all = RECT { left: 0, top: 0, right: c.w, bottom: c.h };
    if let Some(colour) = value.strip_prefix("color:").and_then(|v| u32::from_str_radix(v, 16).ok()) {
        c.round(all, radius, colour, 1.0);
        return;
    }
    let Some(path) = value.strip_prefix("image:") else { return };
    PHOTO.with_borrow_mut(|photo| {
        // Read once, not every second.
        if photo.as_ref().map(|p| p.0.as_str()) != Some(path) {
            *photo = Some((path.to_string(), crate::shell::thumbnail(&w(path), 1024)));
        }
        let Some((_, Some((iw, ih, src)))) = photo.as_ref() else { return };
        let (cw, ch, iw, ih) = (c.w as f32, c.h as f32, *iw, *ih);
        // Fill the card, cropping whatever does not fit.
        let zoom = (cw / iw as f32).max(ch / ih as f32);
        for (i, out) in c.px().iter_mut().enumerate() {
            let (x, y) = ((i as i32 % c.w) as f32 + 0.5, (i as i32 / c.w) as f32 + 0.5);
            let dx = ((x - cw / 2.0).abs() - (cw / 2.0 - radius)).max(0.0);
            let dy = ((y - ch / 2.0).abs() - (ch / 2.0 - radius)).max(0.0);
            let cover = (radius + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0);
            let sx = (((x - cw / 2.0) / zoom + iw as f32 / 2.0) as i32).clamp(0, iw - 1);
            let sy = (((y - ch / 2.0) / zoom + ih as f32 / 2.0) as i32).clamp(0, ih - 1);
            let s = src[(sy * iw + sx) as usize];
            let keep = 1.0 - (s >> 24) as f32 / 255.0 * cover;
            let part = |shift: u32| (((((s >> shift) & 255) as f32 * cover + ((*out >> shift) & 255) as f32 * keep) as u32).min(255)) << shift;
            *out = part(16) | part(8) | part(0);
        }
    });
}

unsafe fn ask_colour() -> Option<String> {
    let mut custom = [0u32; 16];
    let mut c: CHOOSECOLORW = mem::zeroed();
    c.lStructSize = mem::size_of::<CHOOSECOLORW>() as u32;
    c.lpCustColors = custom.as_mut_ptr();
    c.Flags = CC_FULLOPEN;
    if ChooseColorW(&mut c) == 0 { return None; }
    // Windows gives blue-green-red; the canvas uses red-green-blue.
    let v = c.rgbResult;
    Some(format!("color:{:06x}", (v & 255) << 16 | (v & 0xff00) | (v >> 16) & 255))
}

unsafe fn ask_picture() -> Option<String> {
    let filter: Vec<u16> = "Pictures\0*.jpg;*.jpeg;*.png;*.bmp;*.gif;*.webp\0\0".encode_utf16().collect();
    let mut name = [0u16; 1024];
    let mut o: OPENFILENAMEW = mem::zeroed();
    o.lStructSize = mem::size_of::<OPENFILENAMEW>() as u32;
    o.lpstrFilter = filter.as_ptr();
    o.lpstrFile = name.as_mut_ptr();
    o.nMaxFile = name.len() as u32;
    o.Flags = OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR | OFN_EXPLORER;
    if GetOpenFileNameW(&mut o) == 0 { return None; }
    let n = name.iter().position(|&c| c == 0).unwrap_or(0);
    Some(format!("image:{}", String::from_utf16_lossy(&name[..n])))
}

/// Draws over black and over white to get per-pixel transparency, then shows it.
unsafe fn draw(h: HWND) {
    let (time, date) = now();
    let key = String::from_utf16_lossy(&time) + &String::from_utf16_lossy(&date) + &format!("{:?}", crate::depth::frame());
    if SHOWN.with_borrow(|s| *s == key) { return; }
    SHOWN.set(key);
    let d = scale();
    let p = |v: f32| (v * d) as i32;
    let (cw, ch) = (p(440.0), p(138.0));
    let (face, moving) = (font(), MOVING.load(SeqCst));
    let paint = |fill: u32| {
        let c = Canvas::new(cw, ch);
        c.px().fill(fill);
        let all = RECT { left: 0, top: 0, right: cw, bottom: ch };
        if moving {
            c.round(all, 28.0 * d, 0xffffff, 0.55);
            c.round(RECT { left: 2, top: 2, right: cw - 2, bottom: ch - 2 }, 26.0 * d, 0x20242c, 0.35);
        } else {
            background(&c, 28.0 * d);
        }
        let ink = ink();
        for (text, top, bottom, size, weight) in [(&time, 8.0, 96.0, 58.0, 400), (&date, 98.0, 132.0, 16.0, 600)] {
            let r = RECT { left: p(8.0), top: p(top), right: cw - p(8.0), bottom: p(bottom) };
            let shadow = RECT { left: r.left + p(2.0), top: r.top + p(2.0), right: r.right, bottom: r.bottom };
            c.faded(shadow, 0.45, || unsafe { c.draw_text(&face, text, shadow, size * d, weight, 0, DT_CENTER); });
            c.draw_text(&face, text, r, size * d, weight, ink, DT_CENTER);
        }
        c
    };
    let (black, white) = (paint(0), paint(0xffffff));
    for (k, &l) in black.px().iter_mut().zip(white.px().iter()) {
        let alpha = 255 - ((l >> 8) & 255).saturating_sub((*k >> 8) & 255);
        // Never fully clear: 1/255 cannot be seen but still receives clicks.
        *k = alpha.max(1) << 24 | (*k & 0xffffff);
    }
    let mut at: RECT = mem::zeroed();
    GetWindowRect(h, &mut at);
    crate::depth::cut(black.px(), cw, at.left, at.top);
    let (size, origin) = (SIZE { cx: cw, cy: ch }, POINT { x: 0, y: 0 });
    let blend = BLENDFUNCTION { BlendOp: 0, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: 1 };
    UpdateLayeredWindow(h, null_mut(), null(), &size, black.dc, &origin, 0, &blend, ULW_ALPHA);
}

/// The window that holds the desktop icons (Progman, or a WorkerW on some versions).
unsafe fn desktop() -> HWND {
    let (view, worker) = (w("SHELLDLL_DefView"), w("WorkerW"));
    let progman = FindWindowW(w("Progman").as_ptr(), null());
    if !FindWindowExW(progman, null_mut(), view.as_ptr(), null()).is_null() { return progman; }
    let mut top = null_mut();
    loop {
        top = FindWindowExW(null_mut(), top, worker.as_ptr(), null());
        if top.is_null() { return progman; }
        if !FindWindowExW(top, null_mut(), view.as_ptr(), null()).is_null() { return top; }
    }
}

/// Win+D lifts the desktop above everything. If it now covers the clock, lift the clock back.
unsafe fn stay_on_desktop(h: HWND) {
    let mut r: RECT = mem::zeroed();
    GetWindowRect(h, &mut r);
    let under = WindowFromPoint(POINT { x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2 });
    if under.is_null() || GetAncestor(under, GA_ROOT) != desktop() { return; }
    RAISING.store(true, SeqCst);
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
    SetWindowPos(h, HWND_TOPMOST, 0, 0, 0, 0, flags);
    SetWindowPos(h, HWND_NOTOPMOST, 0, 0, 0, 0, flags);
    RAISING.store(false, SeqCst);
}

unsafe fn redraw(h: HWND) { SHOWN.set(String::new()); draw(h); }

unsafe fn options(h: HWND) {
    match menu::popup(h, &["Change font…", "Hide clock", "Depth effect…", "Remove depth effect", "Background…"]) {
        1 => {
            let mut entries: Vec<&str> = FONTS.to_vec();
            entries.extend(["-", "More fonts…"]);
            let choice = menu::popup(h, &entries);
            let picked = match choice.checked_sub(1).and_then(|i| entries.get(i)) {
                Some(&"More fonts…") => ask_font(),
                Some(&name) => Some(name.to_string()),
                None => None,
            };
            if let Some(name) = picked { save("clock-font.txt", &name); redraw(h); }
        }
        2 => toggle(),
        3 => { crate::depth::edit(); redraw(h); }
        4 => { crate::depth::clear(); redraw(h); }
        5 => {
            let picked = match menu::popup(h, &["No background", "Colour…", "Picture…"]) {
                1 => Some(String::new()),
                2 => ask_colour(),
                3 => ask_picture(),
                _ => None,
            };
            if let Some(value) = picked { save("clock-background.txt", &value); redraw(h); }
        }
        _ => {}
    }
}

/// Windows' own font window, with every installed font.
unsafe fn ask_font() -> Option<String> {
    let mut logical: LOGFONTW = mem::zeroed();
    for (to, from) in logical.lfFaceName.iter_mut().zip(font().encode_utf16().take(31)) { *to = from; }
    let mut c: CHOOSEFONTW = mem::zeroed();
    c.lStructSize = mem::size_of::<CHOOSEFONTW>() as u32;
    c.lpLogFont = &mut logical;
    c.Flags = CF_SCREENFONTS | CF_INITTOLOGFONTSTRUCT | CF_NOSIZESEL | CF_NOSTYLESEL;
    if ChooseFontW(&mut c) == 0 { return None; }
    let n = logical.lfFaceName.iter().position(|&ch| ch == 0).unwrap_or(32);
    Some(String::from_utf16_lossy(&logical.lfFaceName[..n]))
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => return if MOVING.load(SeqCst) { HTCAPTION } else { HTCLIENT } as LRESULT,
        WM_WINDOWPOSCHANGING => if !RAISING.load(SeqCst) { (*(lp as *mut WINDOWPOS)).hwndInsertAfter = HWND_BOTTOM; }
        // The cut-out depends on where the clock stands.
        WM_MOVE => if !crate::depth::load().is_empty() { redraw(h) },
        WM_TIMER => if wp == 2 { stay_on_desktop(h) } else { draw(h) },
        // Explorer restarting takes its windows with it: allow a fresh one.
        WM_DESTROY => { let _ = WINDOW.compare_exchange(h as isize, 0, SeqCst, SeqCst); }
        WM_EXITSIZEMOVE => {
            let mut r: RECT = mem::zeroed();
            GetWindowRect(h, &mut r);
            save("clock-position.txt", &format!("{} {}", r.left, r.top));
        }
        // Double-click unlocks the clock for dragging; double-click again locks it.
        WM_LBUTTONDBLCLK | WM_NCLBUTTONDBLCLK => {
            MOVING.fetch_xor(true, SeqCst);
            redraw(h);
            return 0;
        }
        WM_RBUTTONUP | WM_NCRBUTTONUP => { options(h); return 0; }
        _ => {}
    }
    DefWindowProcW(h, msg, wp, lp)
}

/// Fonts installed for this user only are registered by Windows late during sign-in.
/// Loading them ourselves lets the clock use the chosen font from the first second.
unsafe fn load_user_fonts() {
    let key = w("Software\\Microsoft\\Windows NT\\CurrentVersion\\Fonts");
    let mut fonts = null_mut();
    if RegOpenKeyExW(HKEY_CURRENT_USER, key.as_ptr(), 0, KEY_READ, &mut fonts) != 0 { return; }
    for i in 0.. {
        let (mut name, mut value) = ([0u16; 512], [0u16; 1024]);
        let (mut name_length, mut bytes, mut kind) = (512u32, 2046u32, 0u32);
        if RegEnumValueW(fonts, i, name.as_mut_ptr(), &mut name_length, null(), &mut kind, value.as_mut_ptr() as _, &mut bytes) != 0 { break; }
        if kind == REG_SZ { AddFontResourceExW(value.as_ptr(), FR_PRIVATE, null()); }
    }
    RegCloseKey(fonts);
}

unsafe fn open() {
    fonts();
    let (class, inst, d) = (w("FrostShelfClock"), GetModuleHandleW(null()), scale());
    let wc = WNDCLASSW { style: CS_DBLCLKS, lpfnWndProc: Some(proc), hInstance: inst, hCursor: LoadCursorW(null_mut(), IDC_ARROW), lpszClassName: class.as_ptr(), ..mem::zeroed() };
    RegisterClassW(&wc);
    let (cw, ch) = ((440.0 * d) as i32, (138.0 * d) as i32);
    let saved = std::fs::read_to_string(file("clock-position.txt")).ok()
        .and_then(|t| { let (x, y) = t.trim().split_once(' ')?; Some((x.parse::<i32>().ok()?, y.parse::<i32>().ok()?)) });
    let (x, y) = saved.unwrap_or((GetSystemMetrics(SM_CXSCREEN) - cw - (40.0 * d) as i32, (40.0 * d) as i32));
    let (vx, vy) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
    let x = x.clamp(vx, vx + GetSystemMetrics(SM_CXVIRTUALSCREEN) - cw);
    let y = y.clamp(vy, vy + GetSystemMetrics(SM_CYVIRTUALSCREEN) - ch);
    let h = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED, class.as_ptr(), null(), WS_POPUP,
        x, y, cw, ch, desktop(), null_mut(), inst, null());
    if h.is_null() { return; }
    WINDOW.store(h as isize, SeqCst);
    MOVING.store(false, SeqCst);
    redraw(h);
    ShowWindow(h, SW_SHOWNOACTIVATE);
    SetTimer(h, 1, 1000, None);
    SetTimer(h, 3, 33, None); // follows the masks; returns at once when nothing changed
    SetTimer(h, 2, 300, None);
}

/// Reading every user font can take seconds right after sign-in, so it is done once,
/// and at program start on a worker thread.
pub fn fonts() {
    static LOADED: std::sync::Once = std::sync::Once::new();
    LOADED.call_once(|| unsafe { load_user_fonts() });
}

/// Called at program start.
pub unsafe fn resume() { if !enabled() && std::fs::read_to_string(file("clock.txt")).is_ok_and(|t| t == "1") { open(); } }

pub unsafe fn toggle() {
    let h = WINDOW.swap(0, SeqCst) as HWND;
    if h.is_null() { open(); } else { DestroyWindow(h); }
    save("clock.txt", if enabled() { "1" } else { "0" });
}
