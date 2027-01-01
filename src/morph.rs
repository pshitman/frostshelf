//! The main menu grows out of the floating button and shrinks back into it.
//! A click-through overlay does the moving, so the real panel never has to resize.
use crate::{render::Canvas, scale, shell::w};
use std::{cell::RefCell, mem, ptr::{null, null_mut}};
use windows_sys::Win32::{Foundation::*, Graphics::{Dwm::*, Gdi::*}, System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::*};

struct Morph { frame: Canvas, button: Canvas, from: RECT, to: RECT } // rects are relative to the overlay
thread_local! {
    static STATE: RefCell<Option<Morph>> = RefCell::default();
    static WIN: std::cell::Cell<isize> = std::cell::Cell::new(0);
}

unsafe fn window(owner: HWND) -> HWND {
    if WIN.get() != 0 { return WIN.get() as HWND; }
    let (class, inst) = (w("FrostShelfMorph"), GetModuleHandleW(null()));
    let wc = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: class.as_ptr(), ..mem::zeroed() };
    RegisterClassW(&wc);
    let h = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
        class.as_ptr(), null(), WS_POPUP, 0, 0, 1, 1, owner, null_mut(), inst, null());
    SetWindowDisplayAffinity(h, crate::affinity()); // never part of the glass
    let no_transition = 1i32;
    DwmSetWindowAttribute(h, DWMWA_TRANSITIONS_FORCEDISABLED as _, &no_transition as *const _ as _, 4);
    WIN.set(h as isize);
    h
}

/// Shows the overlay at its first frame. `button` and `panel` are screen rectangles.
pub unsafe fn begin(owner: HWND, button: RECT, panel: RECT, card: &Canvas, k: f32) {
    let h = window(owner);
    let d = scale();
    let room = (40.0 * d) as i32; // for the small overshoot
    let all = RECT { left: button.left.min(panel.left) - room, top: button.top.min(panel.top) - room,
        right: button.right.max(panel.right) + room, bottom: button.bottom.max(panel.bottom) + room };
    let local = |r: RECT| RECT { left: r.left - all.left, top: r.top - all.top, right: r.right - all.left, bottom: r.bottom - all.top };
    let icon = Canvas::new((button.right - button.left).max(1), (button.bottom - button.top).max(1));
    icon.button(d);
    let (width, height) = (all.right - all.left, all.bottom - all.top);
    STATE.set(Some(Morph { frame: Canvas::new(width, height), button: icon, from: local(button), to: local(panel) }));
    SetLayeredWindowAttributes(h, 0, 0, LWA_ALPHA);
    step(card, k);
    SetWindowPos(h, HWND_TOPMOST, all.left, all.top, width, height, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    UpdateWindow(h);
    SetLayeredWindowAttributes(h, 0, 255, LWA_ALPHA);
    DwmFlush();
}

/// Draws one frame: 0 is the button, 1 is the open menu.
pub unsafe fn step(card: &Canvas, k: f32) {
    let h = WIN.get() as HWND;
    let d = scale();
    let Some((shape, round)) = STATE.with_borrow(|s| {
        let m = s.as_ref()?;
        let mix = |a: i32, b: i32| a + ((b - a) as f32 * k).round() as i32;
        let shape = RECT { left: mix(m.from.left, m.to.left), top: mix(m.from.top, m.to.top),
            right: mix(m.from.right, m.to.right), bottom: mix(m.from.bottom, m.to.bottom) };
        // The button's own picture covers the start and melts into the menu.
        let t = (k / 0.45).clamp(0.0, 1.0);
        m.frame.morph(card, &m.button, m.to, shape, 1.0 - t * t * (3.0 - 2.0 * t));
        let start = (m.from.right - m.from.left) as f32 / 2.0;
        let round = start + (88.0 * d - start) * k.clamp(0.0, 1.0);
        Some((shape, round as i32))
    }) else { return };
    SetWindowRgn(h, CreateRoundRectRgn(shape.left, shape.top, shape.right + 1, shape.bottom + 1, round, round), 0);
    InvalidateRect(h, &shape, 0);
    UpdateWindow(h);
}

pub unsafe fn end() {
    if WIN.get() != 0 { ShowWindow(WIN.get() as HWND, SW_HIDE); }
    STATE.set(None);
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = mem::zeroed();
            let dc = BeginPaint(h, &mut ps);
            STATE.with_borrow(|s| if let Some(m) = s {
                let d = ps.rcPaint;
                BitBlt(dc, d.left, d.top, d.right - d.left, d.bottom - d.top, m.frame.dc, d.left, d.top, SRCCOPY);
            });
            EndPaint(h, &ps);
        }
        WM_ERASEBKGND => return 1,
        _ => return DefWindowProcW(h, msg, wp, lp),
    }
    0
}
