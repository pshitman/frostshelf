#![windows_subsystem = "windows"]
mod shell;
mod depth;
mod scenes;
mod pixel;
mod create;
mod clock;
mod groups;
mod trash;
mod menu;
mod settings;
mod button;
mod render;
mod preview;
mod images;
mod morph;
mod update;
mod wallpaper;
mod startup;
mod taskbar;
use render::{layout, panel_style, Canvas, Layer};
use std::{sync::{atomic::AtomicBool, Mutex}, time::Instant};
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::Storage::FileSystem::*;
use shell::{w, Item};
use std::{cell::RefCell, mem, ptr::{null, null_mut}, sync::atomic::{AtomicIsize, AtomicU32, Ordering::SeqCst}};
use windows_sys::Win32::{Foundation::*, Graphics::{Dwm::*, Gdi::*}, System::{Com::*, LibraryLoader::*, Threading::*},
    UI::{Input::KeyboardAndMouse::*, Shell::SHEmptyRecycleBinW, WindowsAndMessaging::*}};

const TOGGLE: u32 = WM_APP + 1;
const LOADED: u32 = WM_APP + 2;
const FRAME: u32 = WM_APP + 3;
static AGAIN: AtomicBool = AtomicBool::new(false);
static LOADING: AtomicBool = AtomicBool::new(false);
// True while scrolling or animating: the live glass pauses so frames stay smooth.
static DRAGGING: AtomicBool = AtomicBool::new(false);
static SCROLLING: AtomicBool = AtomicBool::new(false);
static BUSY: AtomicBool = AtomicBool::new(false);
static FRESH: Mutex<Option<Vec<Item>>> = Mutex::new(None);
static BUTTON: AtomicIsize = AtomicIsize::new(0);
const SCROLL: u32 = WM_APP + 4;
const SETTINGS: u32 = WM_APP + 5;
const RELOAD: u32 = WM_APP + 6;
const GLASS: u32 = WM_APP + 7;
static LIVE: AtomicU32 = AtomicU32::new(0);
static BACKDROP: Mutex<Option<Vec<u32>>> = Mutex::new(None);
const BINNED: u32 = WM_APP + 8;
static BINLIST: Mutex<Option<Vec<Item>>> = Mutex::new(None);
const CLICKED: u32 = WM_APP + 11;
const NEWER: u32 = WM_APP + 12;
const RESTART: u32 = WM_APP + 13;
const CLOCK: u32 = WM_APP + 9;
const WATCHING: u32 = WM_APP + 10;
// Which open/close animation the running one uses: the old "grow" or the glass one.
static GROW: AtomicBool = AtomicBool::new(false);
fn grow_chosen() -> bool { std::fs::read_to_string(config().with_file_name("animation.txt")).is_ok_and(|t| t == "grow") }
/// Called from the update threads.
fn update_found() { unsafe { PostMessageW(MAIN.load(SeqCst) as HWND, NEWER, 0, 0); } }
fn update_installed() { unsafe { PostMessageW(MAIN.load(SeqCst) as HWND, RESTART, 0, 0); } }
static SPAWNING: AtomicBool = AtomicBool::new(false);
static MAIN: AtomicIsize = AtomicIsize::new(0);
static SHORTCUT: AtomicU32 = AtomicU32::new(0); // modifiers << 16 | virtual key

#[derive(Default)]
struct State { bin: bool, stash: Vec<Item>, selected: Vec<Vec<u16>>, drag: Option<(i32, i32, Vec<Vec<u16>>)>, band: Option<RECT>, items: Vec<Item>, open: bool, scroll: i32, note: &'static str, taskbar: u32, hid: bool,
    hover: Option<usize>, sheet: Option<Layer>, all: Vec<Item>, query: Vec<u16>, target: i32, pos: f32, vel: f32, scrolling: Option<Instant>, canvas: Option<Canvas>, back: Vec<u32>, anim: Option<(Instant, RECT, bool)> }
thread_local!(static S: RefCell<State> = RefCell::default());

fn config() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("FrostShelf").join("shortcut.txt")
}
/// The program was called GlassDesk before: bring its settings over once.
/// Copied, not moved, because Windows may still point at a picture in the old folder.
fn migrate() {
    fn copy(from: &std::path::Path, to: &std::path::Path) {
        let Ok(entries) = std::fs::read_dir(from) else { return };
        let _ = std::fs::create_dir_all(to);
        for entry in entries.flatten() {
            let (source, target) = (entry.path(), to.join(entry.file_name()));
            if source.is_dir() { copy(&source, &target); } else { let _ = std::fs::copy(source, target); }
        }
    }
    let Some(new) = config().parent().map(|p| p.to_path_buf()) else { return };
    let old = new.with_file_name("GlassDesk");
    if !new.exists() && old.exists() { copy(&old, &new); }
}

fn mods() -> u32 {
    let down = |k: u16| unsafe { GetAsyncKeyState(k as i32) < 0 };
    (if down(VK_MENU) { MOD_ALT } else { 0 }) | (if down(VK_CONTROL) { MOD_CONTROL } else { 0 })
        | (if down(VK_SHIFT) { MOD_SHIFT } else { 0 }) | (if down(VK_LWIN) || down(VK_RWIN) { MOD_WIN } else { 0 })
}
fn is_mouse(vk: u32) -> bool { (4..=6).contains(&vk) } // middle, X1, X2

/// Registers keyboard shortcuts; mouse ones are matched by the hook. Returns false on conflict.
unsafe fn apply(h: HWND, v: u32) -> bool {
    UnregisterHotKey(h, 1);
    let (m, k) = (v >> 16, v & 0xffff);
    if v != 0 && !is_mouse(k) && RegisterHotKey(h, 1, m | MOD_NOREPEAT, k) == 0 { return false; }
    SHORTCUT.store(v, SeqCst);
    true
}

/// Icons are read on a worker thread so the UI and mouse never wait for the shell.
fn load(h: HWND) {
    if LOADING.swap(true, SeqCst) { AGAIN.store(true, SeqCst); return; }
    let h = h as isize;
    std::thread::spawn(move || unsafe {
        CoInitializeEx(null(), COINIT_APARTMENTTHREADED as _);
        shell::items(|list| {
            *FRESH.lock().unwrap() = Some(list);
            PostMessageW(h as HWND, LOADED, 0, 0);
        });
        CoUninitialize();
        LOADING.store(false, SeqCst);
        if AGAIN.swap(false, SeqCst) { PostMessageW(h as HWND, RELOAD, 0, 0); }
    });
}

/// Refreshes the list whenever something is added, removed or renamed on a Desktop.
/// Sleeps until Windows reports a change, so it costs nothing when idle.
fn watch(h: HWND) {
    let h = h as isize;
    for dir in shell::desktop_dirs() {
        let Some(dir) = dir.to_str().map(w) else { continue };
        std::thread::spawn(move || unsafe {
            let change = FindFirstChangeNotificationW(dir.as_ptr(), 0,
                FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE);
            if change == INVALID_HANDLE_VALUE { return; }
            while WaitForSingleObject(change, INFINITE) == WAIT_OBJECT_0 {
                std::thread::sleep(std::time::Duration::from_millis(300)); // let a copy settle
                if FindNextChangeNotification(change) == 0 { break; }
                PostMessageW(h as HWND, RELOAD, 0, 0);
            }
        });
    }
}

fn scale() -> f32 { unsafe { GetDpiForSystem() as f32 / 96.0 } }

/// Rebuilds the visible list from the search text (Arabic and Persian yeh/kaf match each other).
fn filter(s: &mut State) {
    let fold = |t: &[u16]| String::from_utf16_lossy(t).to_lowercase().replace('ي', "ی").replace('ك', "ک");
    let q = fold(&s.query);
    s.items = s.all.iter().filter(|i| fold(&i.name).contains(&q)).cloned().collect();
    for item in &mut s.items { item.group = if s.bin { 0 } else { groups::of(&plain(&item.path)) }; }
    // Groups come first, in their own order; the rest keeps its order.
    s.items.sort_by_key(|i| if i.group > 0 { i.group } else { usize::MAX });
    s.hover = None; s.sheet = None; s.scroll = 0; s.target = 0; s.pos = 0.0; s.scrolling = None;
    BUSY.store(false, SeqCst);
    SCROLLING.store(false, SeqCst);
}

unsafe fn redraw(h: HWND) {
    S.with_borrow_mut(|s| {
        let Some(c) = s.canvas.as_ref() else { return };
        if s.open {
            if s.sheet.is_none() { s.sheet = Some(c.sheet(&s.items, scale())); }
            c.compose(s.sheet.as_ref().unwrap(), &s.back, &s.items, s.scroll, s.hover, &s.query, s.note, scale());
            selection(s, c.w);
        }
    });
    InvalidateRect(h, null(), 0);
}

fn bin_button(d: f32) -> RECT {
    let p = |v: f32| (v * d) as i32;
    RECT { left: p(172.0), top: p(12.0), right: p(316.0), bottom: p(44.0) }
}

/// The Trash / Desktop button. As `turn` goes 0 to 1 the current label leaves
/// upwards and the other one comes in from below.
unsafe fn switch(c: &Canvas, bin: bool, turn: f32, d: f32) {
    let b = bin_button(d);
    let p = |v: f32| (v * d) as i32;
    c.round(b, 16.0 * d, 0xffffff, 0.14);
    let ease = turn * turn * (3.0 - 2.0 * turn);
    for (to_desktop, shift, alpha) in [(bin, -ease * 18.0, 1.0 - ease * 1.6), (!bin, (1.0 - ease) * 18.0, ease * 1.6 - 0.6)] {
        if alpha <= 0.0 { continue; }
        let (glyph, label) = if to_desktop { ("\u{E7F4}", "Desktop") } else { ("\u{E74D}", "Trash") };
        let dy = p(shift);
        c.faded(b, alpha, || unsafe {
            c.glyph(glyph, RECT { left: b.left + p(28.0), top: b.top + p(9.0) + dy, right: b.left + p(48.0), bottom: b.bottom }, 14.0 * d, 0x00ffffff);
            c.text(&w(label), RECT { left: b.left + p(56.0), top: b.top + p(6.0) + dy, right: b.right - p(8.0), bottom: b.bottom }, 13.0 * d, 600, 0x00ffffff, 0);
        });
    }
}

fn load_bin(h: HWND) {
    let h = h as isize;
    std::thread::spawn(move || unsafe {
        CoInitializeEx(null(), COINIT_APARTMENTTHREADED as _);
        trash::items(|list| {
            *BINLIST.lock().unwrap() = Some(list);
            PostMessageW(h as HWND, BINNED, 0, 0);
        });
        CoUninitialize();
    });
}

/// Tiles sink and fade out (`rising` false) or float up into place.
unsafe fn glide(h: HWND, rising: bool) {
    let d = scale();
    let start = Instant::now();
    loop {
        let t = (start.elapsed().as_secs_f32() / if rising { 0.32 } else { 0.22 }).min(1.0);
        let (offset, alpha) = if rising { ((1.0 - t).powi(3) * 130.0, (t * 1.8).min(1.0)) } else { (t * t * 70.0, 1.0 - t) };
        // This loop holds the UI thread, so take new backdrop frames here or the glass freezes.
        if let Some(b) = BACKDROP.lock().unwrap().take() { S.with_borrow_mut(|s| if s.back.len() == b.len() { s.back = b; }); }
        S.with_borrow(|s| if let (Some(c), Some(sheet)) = (&s.canvas, &s.sheet) {
            let moved = sheet.risen((offset * d) as usize, (alpha * 256.0) as u32);
            c.compose(&moved, &s.back, &s.items, s.scroll, None, &s.query, s.note, d);
            switch(c, s.bin, if rising { 0.0 } else { t }, d);
        });
        InvalidateRect(h, null(), 0);
        UpdateWindow(h);
        if t >= 1.0 { break; }
        DwmFlush();
    }
}

/// Switches between the desktop items and the Recycle Bin.
unsafe fn toggle_bin(h: HWND) {
    preview::close();
    glide(h, false);
    let entering = S.with_borrow_mut(|s| {
        s.bin = !s.bin;
        s.query.clear();
        s.selected.clear();
        if s.bin { s.stash = std::mem::take(&mut s.all); } else { s.all = std::mem::take(&mut s.stash); }
        s.note = if s.bin { "Right-click to restore or delete" } else { "" };
        filter(s);
        s.bin
    });
    redraw(h);
    if entering { load_bin(h); } else { glide(h, true); redraw(h); }
}

/// Starts an item on its own thread: an admin prompt or a slow program must
/// never stop the panel from drawing.
fn launch(path: Vec<u16>, verb: &'static str) {
    std::thread::spawn(move || unsafe {
        CoInitializeEx(null(), COINIT_APARTMENTTHREADED as _);
        menu::run(verb, &path);
        CoUninitialize();
    });
}

/// Takes the panel off the screen at once, so the admin prompt does not catch it half-closed.
unsafe fn close_now(h: HWND) {
    preview::close();
    LIVE.fetch_add(1, SeqCst);
    BUSY.store(false, SeqCst);
    S.with_borrow_mut(|s| { s.open = false; s.anim = None; s.scrolling = None; s.back = Vec::new(); s.canvas = None; s.sheet = None; });
    BACKDROP.lock().unwrap().take(); // the last live frame is not needed either
    SetWindowRgn(h, CreateRectRgn(0, 0, 0, 0), 0);
    ShowWindow(h, SW_HIDE);
    ShowWindow(BUTTON.load(SeqCst) as HWND, SW_SHOWNOACTIVATE);
    DwmFlush();
}

/// Screen recording mode: the panel shows up in recordings, and its glass stops being live
/// (a live panel would see itself).
pub fn recording() -> bool { config().with_file_name("record.txt").exists() }
pub fn affinity() -> u32 { if recording() { 0 } else { 0x11 /* exclude from capture */ } }
pub fn toggle_recording() {
    let file = config().with_file_name("record.txt");
    let _ = if recording() { std::fs::remove_file(file) } else { std::fs::write(file, "") };
}

/// A path without its trailing zero.
fn plain(path: &[u16]) -> String { String::from_utf16_lossy(&path[..path.len() - 1]) }

/// Rebuilds the view after the groups changed, keeping the scroll position.
unsafe fn regroup(h: HWND) {
    S.with_borrow_mut(|s| {
        let (scroll, mut r): (i32, RECT) = (s.scroll, mem::zeroed());
        filter(s);
        GetClientRect(h, &mut r);
        s.scroll = scroll.min((layout(&s.items, r.right, scale()).2 - r.bottom).max(0));
        s.target = s.scroll; s.pos = s.scroll as f32; s.selected.clear();
    });
    redraw(h);
}

/// Group actions for the current selection (or the card under the pointer).
unsafe fn group_menu(h: HWND, lp: LPARAM) {
    let (x, y) = ((lp & 0xffff) as i16 as i32, (lp >> 16) as i16 as i32);
    let mut r: RECT = mem::zeroed();
    GetClientRect(h, &mut r);
    let group = S.with_borrow(|s| render::group_cards(&s.items, r.right, scale()).0.iter()
        .find(|(c, ..)| x >= c.left && x < c.right && y + s.scroll >= c.top && y + s.scroll < c.bottom).map(|c| c.1));
    let Some(group) = group else { return };
    match menu::popup(h, &["Edit group…", "Ungroup"]) {
        1 => groups::edit(h, group, &[]),
        2 => groups::remove(group),
        _ => return,
    }
    regroup(h);
}

/// Blue highlight over selected tiles, and the drag box.
fn selection(s: &State, width: i32) {
    let Some(c) = s.canvas.as_ref() else { return };
    let d = scale();
    let top = (56.0 * d) as i32;
    unsafe { switch(c, s.bin, 0.0, d); }
    let (tiles, _, _, (tw, th)) = layout(&s.items, width, d);
    for (item, &(x, y)) in s.items.iter().zip(&tiles) {
        let y = y - s.scroll;
        if y + th > top && s.selected.contains(&item.path) {
            c.round(RECT { left: x, top: y.max(top), right: x + tw, bottom: y + th }, 18.0 * d, 0x4c9dff, 0.34);
        }
    }
    if let Some(b) = s.band {
        c.round(RECT { top: (b.top - s.scroll).max(top), bottom: b.bottom - s.scroll, ..b }, 4.0 * d, 0x4c9dff, 0.24);
    }
}

/// Selects every tile the drag box touches. The box is kept in content coordinates.
unsafe fn drag_to(h: HWND, lp: LPARAM) {
    let (x, y) = ((lp & 0xffff) as i16 as i32, (lp >> 16) as i16 as i32);
    let mut r: RECT = mem::zeroed();
    GetClientRect(h, &mut r);
    S.with_borrow_mut(|s| {
        let Some((ax, ay, base)) = s.drag.clone() else { return };
        let y = y + s.scroll;
        let b = RECT { left: ax.min(x), top: ay.min(y), right: ax.max(x), bottom: ay.max(y) };
        let (tiles, _, _, (tw, th)) = layout(&s.items, r.right, scale());
        let mut selected = base;
        for (item, &(tx, ty)) in s.items.iter().zip(&tiles) {
            if tx < b.right && tx + tw > b.left && ty < b.bottom && ty + th > b.top && !selected.contains(&item.path) {
                selected.push(item.path.clone());
            }
        }
        s.selected = selected;
        s.band = Some(b);
    });
    redraw(h);
    UpdateWindow(h);
}

/// What the open panel shows at a screen position, if the position is on it.
fn panel_under(x: i32, y: i32, w: i32, h: i32) -> Option<Vec<u32>> {
    let mut r: RECT = unsafe { mem::zeroed() };
    unsafe { GetWindowRect(MAIN.load(SeqCst) as HWND, &mut r); }
    S.with_borrow(|s| {
        let c = s.canvas.as_ref().filter(|_| s.open)?;
        let inside = x < r.right && y < r.bottom && x + w > r.left && y + h > r.top;
        inside.then(|| c.crop(x - r.left, y - r.top, w, h))
    })
}

/// While the panel is open, a worker re-reads what is behind it about 30 times a second.
unsafe fn live(h: HWND, r: RECT) {
    let mine = LIVE.fetch_add(1, SeqCst) + 1;
    // Without capture exclusion (before Windows 10 2004) the panel would see itself.
    if SetWindowDisplayAffinity(h, crate::affinity()) == 0 || recording() { return; }
    let (h, d) = (h as isize, scale());
    std::thread::spawn(move || unsafe {
        let canvas = Canvas::new(r.right - r.left, r.bottom - r.top);
        let mut seen = 0;
        let style = panel_style(canvas.w, d);
        while LIVE.load(SeqCst) == mine {
            if BUSY.load(SeqCst) { std::thread::sleep(std::time::Duration::from_millis(30)); continue; }
            migrate();
        let started = Instant::now();
            if let Some(b) = canvas.glass(r.left, r.top, d, &style, &mut seen) {
                *BACKDROP.lock().unwrap() = Some(b);
                PostMessageW(h as HWND, GLASS, 0, 0);
            }
            // Aim for 60 updates a second (30 while a selection box needs the CPU).
            let frame = std::time::Duration::from_millis(if SCROLLING.load(SeqCst) { 150 } else if DRAGGING.load(SeqCst) { 33 } else { 16 });
            std::thread::sleep(frame.saturating_sub(started.elapsed()).max(std::time::Duration::from_millis(3)));
        }
    });
}

/// How long an animation takes, by style and direction.
fn duration(grow: bool, closing: bool) -> f32 {
    match (grow, closing) { (true, true) => 0.30, (true, false) => 0.40, (false, true) => 0.26, (false, false) => 0.34 }
}

/// How far open the panel is (0 to 1) at time `t` (0 to 1) of an animation.
fn openness(grow: bool, closing: bool, t: f32) -> f32 {
    if !grow { return if closing { 1.0 - t } else { t }; }
    if closing {
        // Leaves gently, speeds up, and settles into the button.
        1.0 - if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (2.0 - 2.0 * t).powi(3) / 2.0 }
    } else {
        let u = t - 1.0;
        1.0 + 2.0 * u * u * u + u * u // a very small overshoot
    }
}

/// A second click during an animation turns it around from where it is now.
fn reverse(open: bool) {
    let Some((start, r, closing)) = S.with_borrow(|s| s.anim) else { return };
    if open != closing { return; } // already heading that way
    let grow = GROW.load(SeqCst);
    let now = openness(grow, closing, (start.elapsed().as_secs_f32() / duration(grow, closing)).min(1.0));
    // The moment of the opposite animation that looks closest to this one.
    let distance = |i: &u32| (openness(grow, !closing, *i as f32 / 200.0) - now).abs();
    let t = (0..=200u32).min_by(|a, b| distance(a).total_cmp(&distance(b))).unwrap_or(0) as f32 / 200.0;
    let back = std::time::Duration::from_secs_f32(t * duration(grow, !closing));
    let start = Instant::now().checked_sub(back).unwrap_or_else(Instant::now);
    S.with_borrow_mut(|s| s.anim = Some((start, r, !closing)));
}

thread_local!(static SWITCHED: std::cell::Cell<Option<Instant>> = std::cell::Cell::new(None));

/// A click, shortcut or lost focus asks to open or close. Right after a switch the
/// opposite request is ignored, so a double-click cannot make the panel flash.
unsafe fn request(h: HWND, open: bool, why: &str) {
    let showing = S.with_borrow(|s| s.anim.map_or(s.open, |a| !a.2));
    if showing == open { return; }
    let since = SWITCHED.get().map(|t| t.elapsed().as_millis());
    let ignore = since.is_some_and(|ms| ms < 450);
    note(&format!("{} by {why}, {since:?} ms after the last switch{}", if open { "open" } else { "close" }, if ignore { ": ignored" } else { "" }));
    if ignore { return; }
    SWITCHED.set(Some(Instant::now()));
    set_open(h, open);
}

/// panel.log keeps why the panel opened or closed since the last start.
fn note(line: &str) {
    use std::io::Write;
    let path = config().with_file_name("panel.log");
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|t| t.as_millis() % 10_000_000).unwrap_or(0);
        let _ = writeln!(file, "{time:>8}  {line}");
    }
}

unsafe fn set_open(h: HWND, open: bool) {
    if S.with_borrow(|s| s.anim.is_some()) {
        reverse(open);
        if open { SetForegroundWindow(h); SetFocus(h); }
        return;
    }
    if S.with_borrow(|s| s.open == open) { return; }
    preview::close();
    let button = BUTTON.load(SeqCst) as HWND;
    // The panel floats with a margin around it.
    let (sw, sh) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
    let r = RECT { left: sw * 7 / 100, top: sh * 9 / 100, right: sw - sw * 7 / 100, bottom: sh - sh * 9 / 100 };
    let (w, ht) = (r.right - r.left, r.bottom - r.top);
    if open {
        let canvas = Canvas::new(w, ht);
        let back = canvas.glass(r.left, r.top, scale(), &panel_style(w, scale()), &mut 0).unwrap_or_default();
        S.with_borrow_mut(|s| { s.canvas = Some(canvas); s.back = back; s.sheet = None; s.open = true; if s.bin { s.bin = false; s.all = std::mem::take(&mut s.stash); s.note = ""; }
        s.query.clear(); s.selected.clear(); s.drag = None; s.band = None; filter(s); });
        DRAGGING.store(false, SeqCst);
        SCROLLING.store(false, SeqCst);
        redraw(h);
        SetLayeredWindowAttributes(h, 0, 0, LWA_ALPHA);
        // Cut the window itself to the glass's shape, so no square corners can show around it.
        let round = (88.0 * scale()) as i32; // twice the glass corner radius
        SetWindowRgn(h, CreateRoundRectRgn(0, 0, w + 1, ht + 1, round, round), 0);
        SetWindowPos(h, HWND_TOPMOST, r.left, r.top, w, ht, SWP_SHOWWINDOW | SWP_NOACTIVATE);
        UpdateWindow(h);
        live(h, r);
        SetForegroundWindow(h);
        SetFocus(h);
    }
    S.with_borrow_mut(|s| { s.scrolling = None; s.anim = Some((Instant::now(), r, !open)); });
    BUSY.store(true, SeqCst);
    let grow = grow_chosen();
    GROW.store(grow, SeqCst);
    if grow {
        let mut from: RECT = mem::zeroed();
        GetWindowRect(button, &mut from);
        S.with_borrow(|s| if let Some(c) = &s.canvas { morph::begin(h, from, r, c, if open { 0.0 } else { 1.0 }); });
        // The overlay now stands in for both the button and the panel.
        if open { ShowWindow(button, SW_HIDE); } else { SetLayeredWindowAttributes(h, 0, 0, LWA_ALPHA); }
        S.with_borrow_mut(|s| if let Some(a) = &mut s.anim { a.0 = Instant::now(); });
    } else if !open {
        // Closing starts from the open panel, so the button comes back invisible.
        button::render(button, 1.0, 0.0);
        ShowWindow(button, SW_SHOWNOACTIVATE);
    }
    PostMessageW(h, FRAME, 0, 0);
}

/// The button turns to glass, then the panel fades and rises into place; closing
/// runs the same steps backwards. Windows only blends and moves finished pictures,
/// so it stays smooth at any refresh rate.
unsafe fn frame(h: HWND) {
    let Some((start, r, closing)) = S.with_borrow(|s| s.anim) else { return };
    let grow = GROW.load(SeqCst);
    let t = (start.elapsed().as_secs_f32() / duration(grow, closing)).min(1.0);
    let k = openness(grow, closing, t);
    let smooth = |v: f32| { let v = v.clamp(0.0, 1.0); v * v * (3.0 - 2.0 * v) };
    let (glass, panel) = (smooth(k / 0.4), smooth((k - 0.3) / 0.7));
    let button = BUTTON.load(SeqCst) as HWND;
    if grow {
        S.with_borrow(|s| if let Some(c) = &s.canvas { morph::step(c, k); });
    } else {
        button::render(button, glass, 1.0 - panel);
        let drop = ((1.0 - panel) * 26.0 * scale()) as i32;
        SetWindowPos(h, null_mut(), r.left, r.top + drop, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        SetLayeredWindowAttributes(h, 0, (panel * 255.0) as u8, LWA_ALPHA);
    }
    DwmFlush();
    if t < 1.0 {
        // The next frame is a posted message, which Windows hands out before mouse
        // input. Take clicks here, or they wait until the animation has ended.
        let mut m: MSG = mem::zeroed();
        while PeekMessageW(&mut m, null_mut(), WM_MOUSEFIRST, WM_MOUSELAST, PM_REMOVE) != 0 { DispatchMessageW(&m); }
        PostMessageW(h, FRAME, 0, 0);
        return;
    }
    S.with_borrow_mut(|s| s.anim = None);
    BUSY.store(false, SeqCst);
    if closing {
        LIVE.fetch_add(1, SeqCst); // stop the live glass
        SetWindowRgn(h, CreateRectRgn(0, 0, 0, 0), 0); // nothing left that could flash
        ShowWindow(h, SW_HIDE);
        S.with_borrow_mut(|s| { s.open = false; s.back = Vec::new(); s.canvas = None; s.sheet = None; });
        BACKDROP.lock().unwrap().take(); // the last live frame is not needed either
        button::render(button, 0.0, 1.0);
        if grow { ShowWindow(button, SW_SHOWNOACTIVATE); DwmFlush(); morph::end(); }
        load(h);
    } else {
        if grow { SetLayeredWindowAttributes(h, 0, 255, LWA_ALPHA); UpdateWindow(h); DwmFlush(); morph::end(); }
        ShowWindow(button, SW_HIDE);
        button::render(button, 0.0, 1.0); // ready for whenever it is shown again
        PostMessageW(h, LOADED, 0, 0);
    }
}

/// Eases towards the wheel target, one step per screen refresh.
unsafe fn scroll_step(h: HWND) {
    // The whole scroll runs here, paced by a precise timer: no other message and no
    // wait on the compositor can open a gap between two frames.
    let timer = CreateWaitableTimerExW(null(), null(), 2 /* high resolution */, 0x1F0003);
    let period = std::time::Duration::from_millis(10);
    let mut next = Instant::now();
    loop {
        let mut m: MSG = mem::zeroed();
        while PeekMessageW(&mut m, h, WM_MOUSEWHEEL, WM_MOUSEWHEEL, PM_REMOVE) != 0 { wheel(h, m.wParam); }
        // A click or key ends the glide at once, so it lands on what is really there.
        let interrupted = [(WM_LBUTTONDOWN, WM_LBUTTONDBLCLK), (WM_RBUTTONDOWN, WM_RBUTTONDBLCLK), (WM_MBUTTONDOWN, WM_MBUTTONDBLCLK),
            (WM_KEYDOWN, WM_KEYDOWN), (WM_HOTKEY, WM_HOTKEY)]
            .iter().any(|&(from, to)| PeekMessageW(&mut m, h, from, to, PM_NOREMOVE) != 0);
        let glass = BACKDROP.lock().unwrap().take();
        let again = S.with_borrow_mut(|s| {
            if let Some(b) = glass { if s.back.len() == b.len() { s.back = b; } }
            let Some(last) = s.scrolling else { return false };
            // Critically damped spring: the list speeds up gently, glides and settles
            // without bouncing. Speed carries over from one wheel notch to the next.
            const STIFFNESS: f32 = 12.0; // higher is quicker, lower is softer
            let dt = last.elapsed().as_secs_f32().min(0.05);
            let target = s.target as f32;
            let (offset, decay) = (s.pos - target, (-STIFFNESS * dt).exp());
            let push = (s.vel + STIFFNESS * offset) * dt;
            s.pos = target + (offset + push) * decay;
            s.vel = (s.vel - STIFFNESS * push) * decay;
            if interrupted { s.target = s.pos.round() as i32; s.pos = s.target as f32; s.vel = 0.0; }
            else if (s.pos - target).abs() < 0.5 && s.vel.abs() < 20.0 { s.pos = target; s.vel = 0.0; }
            s.scroll = s.pos.round() as i32;
            s.hover = None;
            s.scrolling = (s.pos != s.target as f32 || s.vel != 0.0).then(Instant::now);
            s.scrolling.is_some()
        });
        SCROLLING.store(again, SeqCst); // the glass yields the CPU to the scroll frames
        let started = Instant::now();
        // Time since the previous frame began: what the eye actually sees.
        if let Some(last) = LAST.replace(Some(started)) {
            let gap = started.duration_since(last).as_millis() as u32;
            let (n, sum, max, slow) = GAPS.get();
            GAPS.set((n + 1, sum + gap, max.max(gap), slow + (gap > 25) as u32));
        }
        redraw(h);
        UpdateWindow(h);
        let spent = started.elapsed().as_micros() as u32;
        let (n, sum, max) = TIMES.get();
        TIMES.set((n + 1, sum + spent, max.max(spent)));
        if !again { break; }
        next += period;
        let now = Instant::now();
        if next <= now { next = now; continue; }
        let due = -((next - now).as_nanos() as i64 / 100);
        if !timer.is_null() && SetWaitableTimer(timer, &due, 0, None, null(), 0) != 0 { WaitForSingleObject(timer, INFINITE); }
        else { DwmFlush(); }
    }
    if !timer.is_null() { CloseHandle(timer); }
    LAST.set(None);
    let (frames, total, worst) = TIMES.replace((0, 0, 0));
    let (n, sum, max, slow) = GAPS.replace((0, 0, 0, 0));
    let report = format!("frames {frames}, average {} ms, slowest {} ms\ngap average {} ms, biggest {max} ms, over 25 ms: {slow}\n",
        total / frames.max(1) / 1000, worst / 1000, sum / n.max(1));
    let _ = std::fs::write(config().with_file_name("scroll.txt"), report);
}
thread_local!(static LAST: std::cell::Cell<Option<Instant>> = std::cell::Cell::new(None));
thread_local!(static GAPS: std::cell::Cell<(u32, u32, u32, u32)> = std::cell::Cell::new((0, 0, 0, 0)));
thread_local!(static TIMES: std::cell::Cell<(u32, u32, u32)> = std::cell::Cell::new((0, 0, 0)));

unsafe fn wheel(h: HWND, wp: WPARAM) {
    if preview::wheel(wp) { return; }
    preview::close();
    let mut r: RECT = mem::zeroed();
    GetClientRect(h, &mut r);
    let start = S.with_borrow_mut(|s| {
        let max = (layout(&s.items, r.right, scale()).2 - r.bottom).max(0);
        // A notch moves a little over one row.
        s.target = (s.target - (wp >> 16) as i16 as i32 * 6 / 5).clamp(0, max);
        let idle = s.scrolling.is_none() && s.target != s.scroll;
        if idle {
            s.vel = 0.0;
            // Pretend one frame has passed, so the first step is already visible.
            let now = Instant::now();
            s.scrolling = Some(now.checked_sub(std::time::Duration::from_millis(16)).unwrap_or(now));
        }
        idle
    });
    if start { PostMessageW(h, SCROLL, 0, 0); }
}

fn cell_at(h: HWND, l: LPARAM) -> Option<usize> {
    let (x, y) = ((l & 0xffff) as i16 as i32, (l >> 16) as i16 as i32);
    let mut r: RECT = unsafe { mem::zeroed() };
    unsafe { GetClientRect(h, &mut r); }
    S.with_borrow(|s| {
        if !s.open || s.anim.is_some() || y < (56.0 * scale()) as i32 { return None; }
        let (tiles, _, _, (tw, th)) = layout(&s.items, r.right, scale());
        tiles.iter().position(|&(tx, ty)| x >= tx && x < tx + tw && y >= ty - s.scroll && y < ty - s.scroll + th)
    })
}

/// What the preview needs to know about a hovered tile.
unsafe fn target(h: HWND, i: usize) -> preview::Target {
    let (mut client, mut panel): (RECT, RECT) = (mem::zeroed(), mem::zeroed());
    GetClientRect(h, &mut client);
    GetWindowRect(h, &mut panel);
    S.with_borrow(|s| {
        let (tiles, _, _, (tw, _)) = layout(&s.items, client.right, scale());
        let item = &s.items[i];
        preview::Target { name: item.name.clone(), path: item.path.clone(), kind: item.kind, tile_x: panel.left + tiles[i].0 + tw / 2, panel }
    })
}

unsafe fn paint(h: HWND) {
    let mut ps: PAINTSTRUCT = mem::zeroed();
    let dc = BeginPaint(h, &mut ps);
    S.with_borrow(|s| if let Some(c) = &s.canvas {
        let d = ps.rcPaint;
        BitBlt(dc, d.left, d.top, d.right - d.left, d.bottom - d.top, c.dc, d.left, d.top, SRCCOPY);
    });
    EndPaint(h, &ps);
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let (open, taskbar) = S.with_borrow(|s| (s.open, s.taskbar));
    let key = wp as u16;
    match msg {
        WM_PAINT => paint(h),
        WM_ERASEBKGND => return 1,
        WM_SETCURSOR if S.with_borrow(|s| s.hover.is_some()) => { SetCursor(LoadCursorW(null_mut(), IDC_HAND)); return 1; }
        FRAME => frame(h),
        CLOCK => clock::resume(),
        // Put the dot on the button, unless an animation is drawing it right now.
        NEWER => if S.with_borrow(|s| s.anim.is_none()) { button::render(BUTTON.load(SeqCst) as HWND, 0.0, 1.0) },
        RESTART => {
            let started = std::env::current_exe().and_then(|e| std::process::Command::new(e)
                .args(["--updated", &std::process::id().to_string()]).spawn()).is_ok();
            if started { DestroyWindow(h); }
        }
        // A mouse button went down somewhere: close if it was in another program.
        CLICKED => {
            let (mut at, mut process): (POINT, u32) = (mem::zeroed(), 0);
            GetCursorPos(&mut at);
            GetWindowThreadProcessId(WindowFromPoint(at), &mut process);
            if process != GetCurrentProcessId() {
                if menu::is_open() { menu::dismiss(); } else if open { request(h, false, "click outside"); }
            }
        }
        WATCHING => { shell::show_icons(false); S.with_borrow_mut(|s| s.hid = true); }
        LOADED => if S.with_borrow(|s| s.anim.is_none()) { let fresh = FRESH.lock().unwrap().take(); if let Some(i) = fresh { S.with_borrow_mut(|s| {
            // A refreshed list must not throw the user back to the top.
            let (scroll, target, pos, scrolling) = (s.scroll, s.target, s.pos, s.scrolling);
            if s.bin { s.stash = i; return; }
            s.all = i;
            filter(s);
            let mut r: RECT = mem::zeroed();
            GetClientRect(h, &mut r);
            let max = (layout(&s.items, r.right, scale()).2 - r.bottom).max(0);
            s.scroll = scroll.min(max); s.target = target.min(max); s.pos = pos.min(max as f32); s.scrolling = scrolling;
            BUSY.store(false, SeqCst);
        }); redraw(h); } }
        WM_MOUSEMOVE if S.with_borrow(|s| s.drag.is_some()) => drag_to(h, lp),
        WM_MOUSEMOVE if S.with_borrow(|s| s.scrolling.is_some()) => {}
        WM_MOUSEMOVE => { let c = cell_at(h, lp); if S.with_borrow(|s| s.open && s.anim.is_none() && s.hover != c) { S.with_borrow_mut(|s| s.hover = c); redraw(h); preview::hover(h, c.map(|i| target(h, i))); } }
        // During an animation, toggle relative to where it is heading.
        WM_HOTKEY | TOGGLE => if !menu::is_open() { let showing = S.with_borrow(|s| s.anim.map_or(s.open, |a| !a.2)); request(h, !showing, if msg == TOGGLE { "button or mouse shortcut" } else { "keyboard shortcut" }) },
        WM_ACTIVATE => if wp & 0xffff == 0 && open && !menu::is_open() { request(h, false, "lost focus") },
        WM_KEYDOWN if key == VK_ESCAPE => {
            if S.with_borrow(|s| !s.selected.is_empty()) { S.with_borrow_mut(|s| s.selected.clear()); redraw(h); }
            else if S.with_borrow(|s| s.query.is_empty()) { set_open(h, false) }
            else { preview::close(); S.with_borrow_mut(|s| { s.query.clear(); filter(s); }); redraw(h); }
        }
        // Just start typing to search.
        WM_CHAR if open && (key >= 32 || key == 8) => {
            preview::close();
            S.with_borrow_mut(|s| { if key == 8 { s.query.pop(); } else { s.query.push(key); } filter(s); });
            redraw(h);
        }
        SETTINGS => { set_open(h, false); settings::open(h); }
        WM_KEYDOWN if open && !S.with_borrow(|s| s.bin) && mods() == MOD_CONTROL && (key == b'C' as u16 || key == b'X' as u16) => {
            let all: Vec<u16> = S.with_borrow(|s| s.selected.concat());
            if !all.is_empty() { menu::to_clipboard(h, &all[..all.len() - 1], key == b'X' as u16); }
        }
        WM_KEYDOWN if open && !S.with_borrow(|s| s.bin) && mods() == MOD_CONTROL && key == b'V' as u16 => {
            if menu::has_files() { menu::paste(h, None, RELOAD); }
        }
        WM_KEYDOWN if open && !S.with_borrow(|s| s.bin) && mods() == MOD_CONTROL && key == b'G' as u16 => {
            let chosen: Vec<String> = S.with_borrow(|s| s.selected.iter().map(|p| plain(p)).collect());
            if !chosen.is_empty() { preview::close(); groups::edit(h, 0, &chosen); regroup(h); }
        }
        WM_KEYDOWN if key == b'Q' as u16 && mods() == MOD_CONTROL => { DestroyWindow(h); }
        // Click selects, Ctrl+click adds or removes, dragging draws a box, double-click opens.
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK if open && S.with_borrow(|s| s.anim.is_none()) => {
            preview::close();
            let ctrl = mods() & MOD_CONTROL != 0;
            let (x, y) = ((lp & 0xffff) as i16 as i32, (lp >> 16) as i16 as i32);
            let b = bin_button(scale());
            if x >= b.left && x < b.right && y >= b.top && y < b.bottom { toggle_bin(h); return 0; }
            if y < (56.0 * scale()) as i32 { return 0; }
            match cell_at(h, lp) {
                Some(i) if msg == WM_LBUTTONDBLCLK && !ctrl && !S.with_borrow(|s| s.bin) => {
                    let path = S.with_borrow(|s| s.items[i].path.clone());
                    close_now(h);
                    launch(path, "");
                }
                Some(i) => S.with_borrow_mut(|s| {
                    let path = s.items[i].path.clone();
                    let was = s.selected.contains(&path);
                    if ctrl && was { s.selected.retain(|p| *p != path); }
                    else if ctrl { s.selected.push(path); }
                    else if !was { s.selected = vec![path]; }
                }),
                None => {
                    SetCapture(h);
                    DRAGGING.store(true, SeqCst);
                    S.with_borrow_mut(|s| {
                        if !ctrl { s.selected.clear(); }
                        s.drag = Some((x, y + s.scroll, s.selected.clone()));
                        s.hover = None;
                    });
                }
            }
            if S.with_borrow(|s| s.open) { redraw(h); UpdateWindow(h); }
        }
        WM_LBUTTONUP | WM_CAPTURECHANGED if S.with_borrow(|s| s.drag.is_some()) => {
            S.with_borrow_mut(|s| { s.drag = None; s.band = None; });
            DRAGGING.store(false, SeqCst);
            if msg == WM_LBUTTONUP { ReleaseCapture(); }
            redraw(h);
        }
        WM_KEYDOWN if key == VK_RETURN && open && !S.with_borrow(|s| s.bin) => {
            let paths = S.with_borrow(|s| s.selected.clone());
            if !paths.is_empty() {
                close_now(h);
                for p in paths { launch(p, ""); }
            }
        }
        WM_RBUTTONUP if open && S.with_borrow(|s| s.anim.is_none() && s.bin) => {
            preview::close();
            if let Some(i) = cell_at(h, lp) {
                S.with_borrow_mut(|s| { let p = s.items[i].path.clone(); if !s.selected.contains(&p) { s.selected = vec![p]; } });
                redraw(h);
            }
            let chosen = S.with_borrow(|s| s.selected.clone());
            let mut entries = Vec::new();
            if cell_at(h, lp).is_some() { entries.extend(["Restore", "Delete permanently", "-"]); }
            entries.push("Empty Recycle Bin");
            let choice = menu::popup(h, &entries);
            match choice.checked_sub(1).and_then(|c| entries.get(c)).copied() {
                Some("Restore") => { for p in &chosen { trash::restore(p); } S.with_borrow_mut(|s| s.selected.clear()); load_bin(h); }
                Some("Delete permanently") => {
                    set_open(h, false);
                    let question = w(&format!("Permanently delete {} item(s)? This cannot be undone.", chosen.len()));
                    if MessageBoxW(null_mut(), question.as_ptr(), w("FrostShelf").as_ptr(), MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2 | MB_TOPMOST) == IDYES {
                        for p in &chosen { trash::purge(p); }
                    }
                }
                // Windows asks for confirmation itself.
                Some("Empty Recycle Bin") => { set_open(h, false); SHEmptyRecycleBinW(null_mut(), null(), 0); }
                _ => {}
            }
        }
        WM_RBUTTONUP if open && S.with_borrow(|s| s.anim.is_none()) => {
            preview::close();
            let item = cell_at(h, lp).map(|i| S.with_borrow(|s| (s.items[i].name.clone(), s.items[i].path.clone(), s.items[i].kind)));
            // Right-clicking outside the selection selects just that item.
            if let Some((_, path, _)) = &item {
                S.with_borrow_mut(|s| if !s.selected.contains(path) { s.selected = vec![path.clone()]; });
                redraw(h);
            }
            let many: Vec<Vec<u16>> = S.with_borrow(|s| s.selected.clone());
            let names: Vec<String> = groups::GROUPS.lock().unwrap().iter().map(|g| format!("Add to {}", g.name)).collect();
            let chosen: Vec<String> = many.iter().map(|p| plain(p)).collect();
            let grouped = chosen.iter().any(|p| groups::of(p) > 0);
            let mut grouping: Vec<&str> = vec!["-", "New group…"];
            grouping.extend(names.iter().take(8).map(String::as_str));
            if grouped { grouping.push("Remove from group"); }
            // Handles a picked grouping entry.
            let group_action = |action: &str| {
                if action == "New group…" { groups::edit(h, 0, &chosen); }
                else if action == "Remove from group" { groups::assign(&chosen, 0); }
                else if let Some(i) = names.iter().position(|n| n == action) { groups::assign(&chosen, i + 1); }
                else { return false; }
                regroup(h);
                true
            };
            if item.is_some() && many.len() > 1 {
                let mut menu_entries = vec!["Open", "-", "Cut", "Copy", "-", "Delete"];
                menu_entries.extend(&grouping);
                let choice = menu::popup(h, &menu_entries);
                if choice > 6 { group_action(menu_entries[choice - 1]); return 0; }
                let all: Vec<u16> = many.concat(); // each path already ends with a zero
                match choice {
                    1 => { close_now(h); for p in &many { launch(p.clone(), ""); } }
                    3 | 4 => menu::to_clipboard(h, &all[..all.len() - 1], choice == 3),
                    6 => { set_open(h, false); menu::recycle(&w(&format!("{} items", many.len())), &all); load(h); }
                    _ => {}
                }
                return 0;
            }
            let mut entries = Vec::new();
            if let Some((_, _, kind)) = &item {
                entries.push("Open");
                if *kind == 0 { entries.push("Run as administrator"); }
                entries.extend(["-", "Cut", "Copy"]);
            }
            // On a folder, paste goes inside it; on empty space, onto the desktop.
            if item.is_none() {
                let mut r: RECT = mem::zeroed();
                GetClientRect(h, &mut r);
                let (x, y) = ((lp & 0xffff) as i16 as i32, (lp >> 16) as i16 as i32);
                let on_card = S.with_borrow(|s| render::group_cards(&s.items, r.right, scale()).0.iter()
                    .any(|(c, ..)| x >= c.left && x < c.right && y + s.scroll >= c.top && y + s.scroll < c.bottom));
                if on_card { group_menu(h, lp); return 0; }
            }
            let folder = item.as_ref().filter(|i| i.2 == 1).map(|i| i.1[..i.1.len() - 1].to_vec());
            if menu::has_files() && (item.is_none() || folder.is_some()) { entries.push("Paste"); }
            if item.is_some() { entries.extend(["-", "Open file location", "Properties", "-", "Delete"]); entries.extend(&grouping); }
            if item.is_none() { entries.push("New…"); }
            if entries.is_empty() { return 0; }
            let choice = menu::popup(h, &entries);
            let Some(&action) = choice.checked_sub(1).and_then(|c| entries.get(c)) else { return 0 };
            if group_action(action) { return 0; }
            if action == "New…" { create::show(h); return 0; }
            if action == "Paste" {
                let folder = folder.map(|mut f| { f.push(0); f });
                menu::paste(h, folder, RELOAD);
            } else if let Some((name, path, _)) = item {
                if action == "Cut" || action == "Copy" { menu::to_clipboard(h, &path, action == "Cut"); return 0; }
                if action == "Run as administrator" || action == "Open" { close_now(h); } else { set_open(h, false); }
                match action {
                    "Open" => launch(path.clone(), ""),
                    "Run as administrator" => launch(path.clone(), "runas"),
                    "Open file location" => menu::reveal(&path),
                    "Properties" => menu::run("properties", &path),
                    "Delete" => { menu::recycle(&name, &path); load(h); }
                    _ => {}
                }
            }
        }
        RELOAD => load(h),
        BINNED => {
            let Some(list) = BINLIST.lock().unwrap().take() else { return 0 };
            let first = S.with_borrow_mut(|s| {
                if !s.bin { return false; }
                let first = s.all.is_empty();
                if list.is_empty() { s.note = "Recycle Bin is empty"; }
                s.all = list;
                filter(s);
                first
            });
            redraw(h);
            if first && S.with_borrow(|s| s.open) { glide(h, true); redraw(h); }
        }
        GLASS => if S.with_borrow(|s| s.open && s.anim.is_none()) {
            let Some(b) = BACKDROP.lock().unwrap().take() else { return 0 };
            S.with_borrow_mut(|s| if s.back.len() == b.len() { s.back = b; });
            // While scrolling, the next scroll frame picks the new backdrop up.
            if S.with_borrow(|s| s.scrolling.is_none()) { redraw(h); UpdateWindow(h); }
        }
        WM_MOUSEWHEEL => wheel(h, wp),
        SCROLL => scroll_step(h),
        WM_TIMER if wp == 2 => hide_icons(h),
        WM_TIMER if wp == taskbar::TIMER => taskbar::refresh(),
        WM_TIMER => { KillTimer(h, 1); if S.with_borrow(|s| s.hid) { shell::show_icons(false) } else { hide_icons(h) } }
        WM_DESTROY => { taskbar::restore(); if S.with_borrow(|s| s.hid) { shell::show_icons(true) } PostQuitMessage(0) }
        m if m == taskbar => { SetTimer(h, 1, 3000, None); clock::resume(); }
        _ => return DefWindowProcW(h, msg, wp, lp),
    }
    0
}

unsafe extern "system" fn mouse(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 {
        let button = match wp as u32 {
            WM_MBUTTONDOWN => 4,
            WM_XBUTTONDOWN => if (*(lp as *const MSLLHOOKSTRUCT)).mouseData >> 16 == 1 { 5 } else { 6 },
            _ => 0,
        };
        if button != 0 && SHORTCUT.load(SeqCst) == (mods() << 16 | button) {
            PostMessageW(MAIN.load(SeqCst) as HWND, TOGGLE, 0, 0);
        } else if matches!(wp as u32, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN) {
            PostMessageW(MAIN.load(SeqCst) as HWND, CLICKED, 0, 0);
        }
    }
    CallNextHookEx(null_mut(), code, wp, lp) // never swallow input
}

/// Hides the desktop icons, retrying while Explorer is still starting after sign-in.
unsafe fn hide_icons(h: HWND) {
    if !shell::icons_ready() { SetTimer(h, 2, 200, None); return; }
    KillTimer(h, 2);
    if S.with_borrow(|s| s.hid) || !shell::icons_visible() { return; }
    // The watchdog restores the icons if this process dies, so hide only once it runs.
    // Starting it can take seconds after sign-in (antivirus, busy disk): not on the UI thread.
    if SPAWNING.swap(true, SeqCst) { return; }
    let h = h as isize;
    std::thread::spawn(move || {
        let watching = std::env::current_exe().and_then(|e| std::process::Command::new(e)
            .args(["--watch", &std::process::id().to_string()]).spawn()).is_ok();
        if watching { PostMessageW(h as HWND, WATCHING, 0, 0); } else { SPAWNING.store(false, SeqCst); }
    });
}

/// Appends how long each start-up step took to startup.log, to find what is slow.
fn mark(start: Instant, step: &str) {
    use std::io::Write;
    let path = config().with_file_name("startup.log");
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{:>6} ms  {step}", start.elapsed().as_millis());
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    unsafe {
        match args.get(1).map(String::as_str) {
            Some("--restore") => { taskbar::restore(); return shell::show_icons(true); }
            // Watchdog: restores icons even if the main process crashes or is killed.
            Some("--watch") => {
                let p = OpenProcess(PROCESS_SYNCHRONIZE, 0, args.get(2).and_then(|a| a.parse().ok()).unwrap_or(0));
                if !p.is_null() { WaitForSingleObject(p, INFINITE); }
                taskbar::restore();
                return shell::show_icons(true);
            }
            _ => {}
        }
        // Started by an update: the previous copy has to be gone first.
        let updated = args.get(1).is_some_and(|a| a == "--updated");
        if updated { update::after(args.get(2).and_then(|a| a.parse().ok()).unwrap_or(0)); }
        CreateMutexW(null(), 0, w("Local\\FrostShelfSingleInstance").as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS { return; }
        let started = Instant::now();
        let _ = std::fs::remove_file(config().with_file_name("startup.log"));
        taskbar::early();
        mark(started, "taskbar");
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_SYSTEM_AWARE);
        groups::load();
        CoInitializeEx(null(), COINIT_APARTMENTTHREADED as _);
        let class = w("FrostShelf");
        let inst = GetModuleHandleW(null());
        let wc = WNDCLASSW { style: CS_DBLCLKS, lpfnWndProc: Some(proc), hInstance: inst,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW), lpszClassName: class.as_ptr(), ..mem::zeroed() };
        RegisterClassW(&wc);
        let h = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED, class.as_ptr(), class.as_ptr(), WS_POPUP,
            0, 0, 56, 56, null_mut(), null_mut(), inst, null());
        if h.is_null() { return; }
        MAIN.store(h as isize, SeqCst);
        SetLayeredWindowAttributes(h, 0, 255, LWA_ALPHA);
        let round = DWMWCP_DONOTROUND;
        DwmSetWindowAttribute(h, DWMWA_WINDOW_CORNER_PREFERENCE as _, &round as *const _ as _, 4);
        let no_transition = 1i32;
        DwmSetWindowAttribute(h, DWMWA_TRANSITIONS_FORCEDISABLED as _, &no_transition as *const _ as _, 4);
        let taskbar = RegisterWindowMessageW(w("TaskbarCreated").as_ptr());
        S.with_borrow_mut(|s| s.taskbar = taskbar);
        BUTTON.store(button::create(h) as isize, SeqCst);
        UpdateWindow(BUTTON.load(SeqCst) as HWND);
        mark(started, "button");
        // Only after the button is on screen: these can be slow right after sign-in.
        wallpaper::resume();
        mark(started, "wallpaper");
        let main = h as isize;
        std::thread::spawn(move || {
            clock::fonts();
            mark(started, "fonts");
            PostMessageW(main as HWND, CLOCK, 0, 0);
        });
        hide_icons(h);
        taskbar::resume(h);
        mark(started, "taskbar timer");
        startup::apply();
        let saved = std::fs::read_to_string(config()).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(0);
        let ok = apply(h, saved);
        if !ok { S.with_borrow_mut(|s| s.note = "Saved shortcut is in use. Choose another in Settings"); }
        // The mouse hook has its own thread, so drawing can never delay the system pointer.
        std::thread::spawn(|| unsafe {
            SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), GetModuleHandleW(null()), 0);
            let mut m: MSG = mem::zeroed();
            while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {}
        });
        load(h);
        watch(h);
        let _ = std::fs::remove_file(config().with_file_name("panel.log"));
        update::clean();
        update::watch(update_found);
        // At sign-in nothing pops up; on a manual first run, offer to set a shortcut.
        let at_sign_in = updated || args.get(1).is_some_and(|a| a == "--startup");
        if !at_sign_in && (saved == 0 || !ok) { settings::open(h); }
        mark(started, "ready for clicks");
        let mut m: MSG = mem::zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 { TranslateMessage(&m); DispatchMessageW(&m); }
    }
}
