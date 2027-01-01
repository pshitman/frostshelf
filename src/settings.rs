//! Settings window: record, save, cancel or clear the activation shortcut.
use crate::{apply, config, is_mouse, mods, scale, shell::w, SHORTCUT};
use std::{cell::Cell, mem, ptr::{null, null_mut}, sync::atomic::Ordering::SeqCst};
use windows_sys::Win32::{Foundation::*, Graphics::Gdi::*, System::LibraryLoader::GetModuleHandleW,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*}};

thread_local! {
    static WIN: Cell<isize> = Cell::new(0);
    static MAIN: Cell<isize> = Cell::new(0);
    static SAVED: Cell<u32> = Cell::new(0);
    static PENDING: Cell<u32> = Cell::new(0);
    static RECORDING: Cell<bool> = Cell::new(false);
}

fn name(v: u32) -> String {
    if v == 0 { return "(none)".into(); }
    let (m, k) = (v >> 16, v & 0xffff);
    let mut s = String::new();
    for (bit, n) in [(MOD_CONTROL, "Ctrl + "), (MOD_ALT, "Alt + "), (MOD_SHIFT, "Shift + "), (MOD_WIN, "Win + ")] {
        if m & bit != 0 { s += n; }
    }
    if is_mouse(k) { return s + ["Middle button", "Mouse 4", "Mouse 5"][k as usize - 4]; }
    let mut b = [0u16; 32];
    let n = unsafe { GetKeyNameTextW((MapVirtualKeyW(k, 0) << 16) as i32, b.as_mut_ptr(), 32) };
    s + &String::from_utf16_lossy(&b[..n as usize])
}

unsafe fn show(h: HWND, status: &str) {
    SetWindowTextW(GetDlgItem(h, 10), w(&format!("Current shortcut:  {}", name(PENDING.get()))).as_ptr());
    SetWindowTextW(GetDlgItem(h, 11), w(status).as_ptr());
}

pub unsafe fn open(main: HWND) {
    if WIN.get() != 0 { SetForegroundWindow(WIN.get() as HWND); return; }
    let (class, inst, d) = (w("FrostShelfSettings"), GetModuleHandleW(null()), scale());
    let wc = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        hbrBackground: (COLOR_BTNFACE + 1) as _, lpszClassName: class.as_ptr(), ..mem::zeroed() };
    RegisterClassW(&wc);
    let p = |v: i32| (v as f32 * d) as i32;
    let h = CreateWindowExW(WS_EX_TOPMOST, class.as_ptr(), w("FrostShelf – Activation Shortcut").as_ptr(), WS_CAPTION | WS_SYSMENU,
        (GetSystemMetrics(SM_CXSCREEN) - p(460)) / 2, (GetSystemMetrics(SM_CYSCREEN) - p(210)) / 2, p(460), p(210),
        null_mut(), null_mut(), inst, null());
    let font = CreateFontW(-p(14), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, w("Segoe UI").as_ptr());
    let add = |kind: &str, text: &str, id: usize, x: i32, y: i32, cx: i32| {
        let c = CreateWindowExW(0, w(kind).as_ptr(), w(text).as_ptr(), WS_CHILD | WS_VISIBLE, p(x), p(y), p(cx), p(32), h, id as _, inst, null());
        SendMessageW(c, WM_SETFONT, font as usize, 1);
    };
    add("STATIC", "", 10, 20, 16, 410);
    add("STATIC", "", 11, 20, 52, 410);
    for (i, text) in ["Record Shortcut", "Save", "Cancel", "Clear"].iter().enumerate() {
        let (x, cx) = [(20, 140), (170, 82), (260, 82), (350, 82)][i];
        add("BUTTON", text, i + 1, x, 108, cx);
    }
    WIN.set(h as isize);
    MAIN.set(main as isize);
    SAVED.set(SHORTCUT.load(SeqCst));
    PENDING.set(SAVED.get());
    RECORDING.set(false);
    apply(main, 0); // release the current shortcut so it can be recorded again
    show(h, "Press “Record Shortcut” to choose a new one.");
    ShowWindow(h, SW_SHOW);
    SetForegroundWindow(h);
}

unsafe fn capture(h: HWND, v: u32) {
    let main = MAIN.get() as HWND;
    let free = apply(main, v);
    apply(main, 0);
    RECORDING.set(false);
    if free { PENDING.set(v); show(h, "Press Save to keep it."); } else { show(h, "That shortcut is already in use. Record another."); }
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let key = wp as u16;
    match msg {
        WM_COMMAND => match wp & 0xffff {
            1 => { RECORDING.set(true); SetFocus(h); show(h, "Press keys, or click Middle / Mouse 4 / Mouse 5 here…"); }
            2 => {
                let v = PENDING.get();
                let p = config();
                if !apply(MAIN.get() as HWND, v) { show(h, "That shortcut is already in use."); }
                else if std::fs::create_dir_all(p.parent().unwrap()).and_then(|_| std::fs::write(&p, v.to_string())).is_err() {
                    show(h, "Could not save the settings file.");
                } else { SAVED.set(v); DestroyWindow(h); }
            }
            3 | 2000 => { DestroyWindow(h); }
            4 => { PENDING.set(0); RECORDING.set(false); show(h, "Press Save to remove the shortcut."); }
            _ => {}
        },
        WM_KEYDOWN | WM_SYSKEYDOWN if RECORDING.get() => {
            let m = mods();
            if key == VK_ESCAPE { RECORDING.set(false); show(h, "Recording cancelled."); }
            else if ![VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN].contains(&key) && lp & (1 << 30) == 0 {
                if m != 0 || (VK_F1..=VK_F24).contains(&key) { capture(h, m << 16 | key as u32); }
                else { show(h, "Add Ctrl, Alt, Shift or Win (or use an F-key)."); }
            }
        }
        WM_MBUTTONDOWN if RECORDING.get() => capture(h, mods() << 16 | 4),
        WM_XBUTTONDOWN if RECORDING.get() => capture(h, mods() << 16 | if (wp >> 16) == 1 { 5 } else { 6 }),
        WM_DESTROY => { apply(MAIN.get() as HWND, SAVED.get()); WIN.set(0); }
        _ => return DefWindowProcW(h, msg, wp, lp),
    }
    0
}
