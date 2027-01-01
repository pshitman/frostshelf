//! App groups: a name, a tint and the items in it. Files are never moved.
use crate::{config, menu, render::Canvas, scale, shell::w};
use std::{cell::RefCell, mem, ptr::{null, null_mut}, sync::Mutex};
use windows_sys::Win32::{Foundation::*, Graphics::{Dwm::*, Gdi::*}, System::LibraryLoader::GetModuleHandleW,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*}};

#[derive(Clone)]
pub struct Group { pub name: String, pub color: u32, pub paths: Vec<String> }

pub static GROUPS: Mutex<Vec<Group>> = Mutex::new(Vec::new());
pub const COLORS: [u32; 8] = [0x4c9dff, 0x8b6cff, 0xff5fa2, 0xff5a5a, 0xff9f43, 0xf7d046, 0x3ecf7a, 0x2ec9c3];

fn file() -> std::path::PathBuf { config().with_file_name("groups.txt") }

pub fn load() {
    let text = std::fs::read_to_string(file()).unwrap_or_default();
    *GROUPS.lock().unwrap() = text.lines().filter_map(|line| {
        let mut part = line.split('\t');
        let color = u32::from_str_radix(part.next()?, 16).ok()?;
        Some(Group { color, name: part.next()?.to_string(), paths: part.map(str::to_string).collect() })
    }).collect();
}

fn save(groups: &[Group]) {
    let text: String = groups.iter().map(|g| format!("{:06x}\t{}\t{}\n", g.color, g.name, g.paths.join("\t"))).collect();
    let path = file();
    if let Some(dir) = path.parent() { let _ = std::fs::create_dir_all(dir); }
    let _ = std::fs::write(path, text);
}

/// 1-based group of a path, 0 if it is in none.
pub fn of(path: &str) -> usize {
    GROUPS.lock().unwrap().iter().position(|g| g.paths.iter().any(|p| p == path)).map_or(0, |i| i + 1)
}

/// Moves `paths` into group `to` (1-based), or out of every group when `to` is 0. Empty groups go.
pub fn assign(paths: &[String], to: usize) {
    let mut groups = GROUPS.lock().unwrap();
    for (i, g) in groups.iter_mut().enumerate() {
        g.paths.retain(|p| !paths.contains(p));
        if i + 1 == to { g.paths.extend_from_slice(paths); }
    }
    groups.retain(|g| !g.paths.is_empty());
    save(&groups);
}

pub fn remove(group: usize) {
    let mut groups = GROUPS.lock().unwrap();
    if group >= 1 && group <= groups.len() { groups.remove(group - 1); save(&groups); }
}

// ---- the editor window ------------------------------------------------------

static PLAIN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
fn plain() -> bool { PLAIN.load(std::sync::atomic::Ordering::SeqCst) }

struct Edit { name: Vec<u16>, color: usize, done: Option<bool>, title: &'static str }
thread_local!(static E: RefCell<Edit> = RefCell::new(Edit { name: Vec::new(), color: 0, done: None, title: "" }));

fn rect(x: f32, y: f32, width: f32, height: f32) -> RECT {
    let d = scale();
    RECT { left: (x * d) as i32, top: (y * d) as i32, right: ((x + width) * d) as i32, bottom: ((y + height) * d) as i32 }
}
fn swatch(i: usize) -> RECT { rect(28.0 + i as f32 * 46.0, 150.0, 32.0, 32.0) }
fn inside(r: RECT, x: i32, y: i32) -> bool { x >= r.left && x < r.right && y >= r.top && y < r.bottom }

unsafe fn draw(h: HWND) {
    let mut ps: PAINTSTRUCT = mem::zeroed();
    let dc = BeginPaint(h, &mut ps);
    let mut r: RECT = mem::zeroed();
    GetClientRect(h, &mut r);
    let d = scale();
    let c = Canvas::new(r.right, r.bottom);
    E.with_borrow(|e| {
        let color = COLORS[e.color];
        c.round(r, 0.0, 0x232028, 1.0);
        c.round(r, 0.0, color, 0.16); // the whole card takes the chosen tint
        c.text(&w(e.title), rect(28.0, 20.0, 380.0, 30.0), 19.0 * d, 600, 0x00ffffff, 0);
        c.round(rect(28.0, 66.0, 364.0, 42.0), 12.0 * d, 0xffffff, 0.10);
        c.round(rect(40.0, 105.0, 340.0, 2.0), 0.0, color, 1.0);
        let mut shown = e.name.clone();
        shown.push('|' as u16);
        shown.push(0);
        c.text(&shown, rect(42.0, 76.0, 336.0, 28.0), 16.0 * d, 400, 0x00ffffff, 0);
        if !plain() {
        c.text(&w("Background colour"), rect(28.0, 122.0, 300.0, 22.0), 12.0 * d, 600, 0x00c8c0c0, 0);
        for (i, &col) in COLORS.iter().enumerate() {
            let s = swatch(i);
            if i == e.color {
                let ring = RECT { left: s.left - (4.0 * d) as i32, top: s.top - (4.0 * d) as i32, right: s.right + (4.0 * d) as i32, bottom: s.bottom + (4.0 * d) as i32 };
                c.round(ring, 20.0 * d, 0xffffff, 0.95);
            }
            c.round(s, 16.0 * d, col, 1.0);
        }
        }
        c.round(rect(180.0, 208.0, 96.0, 38.0), 19.0 * d, 0xffffff, 0.12);
        c.text(&w("Cancel"), rect(180.0, 217.0, 96.0, 24.0), 14.0 * d, 600, 0x00ffffff, DT_CENTER);
        c.round(rect(288.0, 208.0, 104.0, 38.0), 19.0 * d, color, if e.name.is_empty() { 0.35 } else { 1.0 });
        c.text(&w("Save"), rect(288.0, 217.0, 104.0, 24.0), 14.0 * d, 600, 0x00ffffff, DT_CENTER);
    });
    BitBlt(dc, 0, 0, r.right, r.bottom, c.dc, 0, 0, SRCCOPY);
    EndPaint(h, &ps);
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let (x, y) = ((lp & 0xffff) as i16 as i32, (lp >> 16) as i16 as i32);
    let finish = |save: bool| E.with_borrow_mut(|e| if !save || !e.name.is_empty() { e.done = Some(save) });
    match msg {
        WM_PAINT => { draw(h); return 0; }
        WM_LBUTTONDOWN => {
            if let Some(i) = (0..COLORS.len()).filter(|_| !plain()).find(|&i| inside(swatch(i), x, y)) { E.with_borrow_mut(|e| e.color = i); }
            else if inside(rect(180.0, 208.0, 96.0, 38.0), x, y) { finish(false); }
            else if inside(rect(288.0, 208.0, 104.0, 38.0), x, y) { finish(true); }
        }
        WM_KEYDOWN if wp as u16 == VK_ESCAPE => finish(false),
        WM_KEYDOWN if wp as u16 == VK_RETURN => finish(true),
        WM_CHAR if wp >= 32 || wp == 8 => E.with_borrow_mut(|e| {
            if wp == 8 { e.name.pop(); } else if e.name.len() < 32 { e.name.push(wp as u16); }
        }),
        WM_CLOSE => { finish(false); return 0; }
        _ => return DefWindowProcW(h, msg, wp, lp),
    }
    InvalidateRect(h, null(), 0);
    0
}

unsafe fn show(owner: HWND) {
    let (class, inst, d) = (w("FrostShelfGroup"), GetModuleHandleW(null()), scale());
    let wc = WNDCLASSW { style: CS_DROPSHADOW, lpfnWndProc: Some(proc), hInstance: inst, hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        lpszClassName: class.as_ptr(), ..mem::zeroed() };
    RegisterClassW(&wc);
    let (cw, ch) = ((420.0 * d) as i32, (270.0 * d) as i32);
    menu::hold(true); // the panel must stay open underneath
    let h = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED, class.as_ptr(), null(), WS_POPUP,
        (GetSystemMetrics(SM_CXSCREEN) - cw) / 2, (GetSystemMetrics(SM_CYSCREEN) - ch) / 2, cw, ch, owner, null_mut(), inst, null());
    let round = DWMWCP_ROUND;
    DwmSetWindowAttribute(h, DWMWA_WINDOW_CORNER_PREFERENCE as _, &round as *const _ as _, 4);
    SetWindowDisplayAffinity(h, crate::affinity());
    SetLayeredWindowAttributes(h, 0, 0, LWA_ALPHA);
    ShowWindow(h, SW_SHOW);
    EnableWindow(owner, 0);
    SetForegroundWindow(h);
    SetFocus(h);
    UpdateWindow(h);
    for step in 1..=20u32 { SetLayeredWindowAttributes(h, 0, (step * 250 / 20) as u8, LWA_ALPHA); DwmFlush(); }
    let mut msg: MSG = mem::zeroed();
    while E.with_borrow(|e| e.done.is_none()) {
        if GetMessageW(&mut msg, null_mut(), 0, 0) <= 0 { PostQuitMessage(0); break; }
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    EnableWindow(owner, 1);
    SetForegroundWindow(owner);
    DestroyWindow(h);
    menu::hold(false);
}

/// Asks for a name. None if cancelled.
pub unsafe fn ask_name(owner: HWND, title: &'static str, initial: &str) -> Option<String> {
    PLAIN.store(true, std::sync::atomic::Ordering::SeqCst);
    E.with_borrow_mut(|e| *e = Edit { name: initial.encode_utf16().collect(), color: 0, done: None, title });
    show(owner);
    PLAIN.store(false, std::sync::atomic::Ordering::SeqCst);
    E.with_borrow(|e| (e.done == Some(true)).then(|| String::from_utf16_lossy(&e.name)))
}

/// Shows the editor. `group` 0 creates one from `paths`; otherwise that group is renamed or recoloured.
pub unsafe fn edit(owner: HWND, group: usize, paths: &[String]) {
    let current = group.checked_sub(1).and_then(|i| GROUPS.lock().unwrap().get(i).cloned());
    let next = GROUPS.lock().unwrap().len() % COLORS.len();
    E.with_borrow_mut(|e| *e = Edit {
        name: current.as_ref().map(|g| g.name.encode_utf16().collect()).unwrap_or_default(),
        color: current.as_ref().and_then(|g| COLORS.iter().position(|&c| c == g.color)).unwrap_or(next),
        done: None,
        title: if group == 0 { "New group" } else { "Edit group" },
    });
    show(owner);
    let (save_it, name, color) = E.with_borrow(|e| (e.done == Some(true), String::from_utf16_lossy(&e.name).replace('\t', " "), COLORS[e.color]));
    if !save_it { return; }
    if let Some(i) = group.checked_sub(1) {
        let mut groups = GROUPS.lock().unwrap();
        if let Some(g) = groups.get_mut(i) { g.name = name; g.color = color; }
        save(&groups);
    } else {
        GROUPS.lock().unwrap().push(Group { name, color, paths: Vec::new() });
        let to = GROUPS.lock().unwrap().len();
        assign(paths, to);
    }
}
