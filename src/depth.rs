//! "Depth effect": the person outlines the subject of the wallpaper once, and the
//! clock is cut away there, so it seems to stand behind it.
use crate::{config, shell::w};
use std::{cell::RefCell, mem, ptr::{null, null_mut}};
use windows_sys::Win32::{Foundation::*, Graphics::Gdi::*, System::LibraryLoader::GetModuleHandleW,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*}};

type Points = Vec<(i32, i32)>;
thread_local!(static DRAWN: RefCell<(Points, Option<bool>)> = RefCell::default());

fn file() -> std::path::PathBuf { config().with_file_name("depth.txt") }
fn wallpaper() -> String { std::fs::read_to_string(config().with_file_name("wallpaper.txt")).unwrap_or_default().trim().to_string() }

/// The outline, only while the wallpaper it was drawn on is still in use.
pub fn load() -> Points {
    let text = std::fs::read_to_string(file()).unwrap_or_default();
    let mut lines = text.lines();
    if lines.next() != Some(wallpaper().as_str()) { return Vec::new(); }
    lines.filter_map(|l| { let (x, y) = l.split_once(' ')?; Some((x.parse().ok()?, y.parse().ok()?)) }).collect()
}
pub fn clear() { let _ = std::fs::remove_file(file()); }

fn inside(p: &Points, x: f32, y: f32) -> bool {
    let mut hit = false;
    let mut last = p[p.len() - 1];
    for &point in p {
        let (ax, ay, bx, by) = (last.0 as f32, last.1 as f32, point.0 as f32, point.1 as f32);
        if (ay > y) != (by > y) && x < (bx - ax) * (y - ay) / (by - ay) + ax { hit = !hit; }
        last = point;
    }
    hit
}

/// Per-frame subject masks made by tools/make_depth.py, stored as `<video>.depth`.
struct Masks { width: usize, height: usize, fps: f32, offsets: Vec<usize>, data: Vec<u8> }
thread_local!(static MASKS: RefCell<(Option<std::time::Instant>, String, Option<Masks>)> = RefCell::default());

fn read(path: &str) -> Option<Masks> {
    let b = std::fs::read(format!("{path}.depth")).ok()?;
    let number = |at: usize| Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?));
    if b.get(..4)? != b"GDD1" { return None; }
    let (width, height, count) = (number(4)? as usize, number(8)? as usize, number(16)? as usize);
    let fps = f32::from_bits(number(12)?);
    if width == 0 || height == 0 || width * height > 1_000_000 || count == 0 || count > 100_000 { return None; }
    let offsets = (0..=count).map(|i| number(20 + i * 4).map(|v| v as usize)).collect::<Option<Vec<_>>>()?;
    Some(Masks { width, height, fps, offsets, data: b.get(24 + count * 4..)?.to_vec() })
}

/// Runs `f` with the masks of the current wallpaper, looked up again once a second.
fn masks<T>(f: impl FnOnce(&Masks) -> T) -> Option<T> {
    MASKS.with_borrow_mut(|m| {
        if m.0.is_none_or(|t| t.elapsed().as_secs() >= 1) {
            let path = wallpaper();
            if path != m.1 || m.2.is_none() { m.2 = read(&path); m.1 = path; }
            m.0 = Some(std::time::Instant::now());
        }
        m.2.as_ref().map(f)
    })
}

fn index(m: &Masks) -> usize {
    let seconds = crate::wallpaper::POSITION.load(std::sync::atomic::Ordering::SeqCst).max(0) as f64 / 1e7;
    ((seconds * m.fps as f64) as usize).min(m.offsets.len() - 2)
}

/// The mask frame on screen now, if this wallpaper has masks.
pub fn frame() -> Option<usize> { masks(index) }

unsafe fn cut_frame(m: &Masks, px: &mut [u32], width: i32, left: i32, top: i32) {
    let i = index(m);
    let Some(runs) = m.data.get(m.offsets[i]..m.offsets[i + 1]) else { return };
    let mut mask = Vec::with_capacity(m.width * m.height);
    for r in runs.chunks_exact(2) { mask.resize((mask.len() + r[0] as usize).min(m.width * m.height), r[1]); }
    mask.resize(m.width * m.height, 0);
    // The video fills the screen keeping its shape, centred.
    let (sw, sh) = (GetSystemMetrics(SM_CXSCREEN) as f32, GetSystemMetrics(SM_CYSCREEN) as f32);
    let scale = (sw / m.width as f32).min(sh / m.height as f32);
    let (ox, oy) = ((sw - m.width as f32 * scale) / 2.0, (sh - m.height as f32 * scale) / 2.0);
    for (p, pixel) in px.iter_mut().enumerate() {
        if *pixel >> 24 == 0 { continue; }
        let x = (((left + p as i32 % width) as f32 - ox) / scale - 0.5).clamp(0.0, m.width as f32 - 1.0);
        let y = (((top + p as i32 / width) as f32 - oy) / scale - 0.5).clamp(0.0, m.height as f32 - 1.0);
        let (i, j, fx, fy) = (x as usize, y as usize, x.fract(), y.fract());
        let at = |a: usize, b: usize| mask[b.min(m.height - 1) * m.width + a.min(m.width - 1)] as f32;
        let cover = at(i, j) * (1.0 - fx) * (1.0 - fy) + at(i + 1, j) * fx * (1.0 - fy) + at(i, j + 1) * (1.0 - fx) * fy + at(i + 1, j + 1) * fx * fy;
        let keep = 255 - cover as u32;
        *pixel = pixel.to_le_bytes().iter().rev().fold(0, |out, &c| out << 8 | c as u32 * keep / 255);
    }
}

/// Fades out the premultiplied pixels that fall on the subject (4 samples for a smooth edge).
pub fn cut(px: &mut [u32], width: i32, left: i32, top: i32) {
    // Automatic masks win over a hand-drawn outline.
    if masks(|m| unsafe { cut_frame(m, px, width, left, top) }).is_some() { return; }
    let p = load();
    if p.len() < 3 { return; }
    for (i, pixel) in px.iter_mut().enumerate() {
        if *pixel >> 24 == 0 { continue; }
        let (x, y) = ((left + i as i32 % width) as f32, (top + i as i32 / width) as f32);
        let free = [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)].iter().filter(|s| !inside(&p, x + s.0, y + s.1)).count() as u32;
        if free < 4 { *pixel = pixel.to_le_bytes().iter().rev().fold(0, |out, &c| out << 8 | c as u32 * free / 4); }
    }
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let point = ((lp & 0xffff) as i16 as i32, (lp >> 16) as i16 as i32);
    let finish = |keep: bool| DRAWN.with_borrow_mut(|d| if !keep || d.0.len() >= 3 { d.1 = Some(keep) });
    match msg {
        WM_LBUTTONDOWN => DRAWN.with_borrow_mut(|d| d.0.push(point)),
        WM_RBUTTONUP => finish(true),
        WM_KEYDOWN if wp as u16 == VK_RETURN => finish(true),
        WM_KEYDOWN if wp as u16 == VK_ESCAPE => finish(false),
        WM_KEYDOWN if wp as u16 == VK_BACK => DRAWN.with_borrow_mut(|d| { d.0.pop(); }),
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = mem::zeroed();
            let dc = BeginPaint(h, &mut ps);
            let pen = CreatePen(PS_SOLID, 5, 0x00ffffff);
            let old = SelectObject(dc, pen);
            DRAWN.with_borrow(|d| for (i, &(x, y)) in d.0.iter().enumerate() {
                if i == 0 { MoveToEx(dc, x, y, null_mut()); } else { LineTo(dc, x, y); }
                Ellipse(dc, x - 6, y - 6, x + 6, y + 6);
                MoveToEx(dc, x, y, null_mut());
            });
            SelectObject(dc, old);
            DeleteObject(pen);
            SetBkMode(dc, TRANSPARENT as _);
            SetTextColor(dc, 0x00ffffff);
            let help = w("Click around the subject  ·  Right-click or Enter: save  ·  Backspace: undo  ·  Esc: cancel");
            TextOutW(dc, 40, 40, help.as_ptr(), help.len() as i32 - 1);
            EndPaint(h, &ps);
            return 0;
        }
        _ => return DefWindowProcW(h, msg, wp, lp),
    }
    InvalidateRect(h, null(), 1);
    0
}

/// A dimmed full-screen sheet on which the outline is clicked.
pub unsafe fn edit() {
    DRAWN.set((Vec::new(), None));
    let (class, inst) = (w("FrostShelfDepth"), GetModuleHandleW(null()));
    let wc = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, hCursor: LoadCursorW(null_mut(), IDC_CROSS),
        hbrBackground: GetStockObject(BLACK_BRUSH) as _, lpszClassName: class.as_ptr(), ..mem::zeroed() };
    RegisterClassW(&wc);
    let h = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED, class.as_ptr(), null(), WS_POPUP,
        0, 0, GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN), null_mut(), null_mut(), inst, null());
    SetLayeredWindowAttributes(h, 0, 110, LWA_ALPHA);
    ShowWindow(h, SW_SHOW);
    SetForegroundWindow(h);
    SetFocus(h);
    let mut msg: MSG = mem::zeroed();
    while DRAWN.with_borrow(|d| d.1.is_none()) {
        if GetMessageW(&mut msg, null_mut(), 0, 0) <= 0 { PostQuitMessage(0); break; }
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    DestroyWindow(h);
    DRAWN.with_borrow(|d| if d.1 == Some(true) {
        let points: String = d.0.iter().map(|p| format!("{} {}\n", p.0, p.1)).collect();
        let _ = std::fs::write(file(), format!("{}\n{points}", wallpaper()));
    });
}
