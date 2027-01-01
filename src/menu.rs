//! Right-click menu for one item.
use crate::{render::{render_glass, Canvas, Style}, scale, shell::w};
use std::{cell::{Cell, RefCell}, mem, ptr::{null, null_mut}, sync::atomic::{AtomicBool, Ordering::SeqCst}};
use windows_sys::Win32::{Foundation::*, Graphics::{Dwm::*, Gdi::*},
    System::{Com::*, DataExchange::*, LibraryLoader::GetModuleHandleW, Memory::*},
    UI::{Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*}};

static OPEN: AtomicBool = AtomicBool::new(false);
pub fn is_open() -> bool { OPEN.load(SeqCst) }
/// Lets another popup window keep the panel open.
pub fn hold(on: bool) { OPEN.store(on, SeqCst) }
static OUTSIDE: AtomicBool = AtomicBool::new(false);
/// A click landed in another program. Mouse capture alone misses it when Windows
/// did not let the menu become the foreground window.
pub fn dismiss() {
    if OPEN.load(SeqCst) { OUTSIDE.store(true, SeqCst); DONE.set(Some(0)); }
}

thread_local! {
    static ROWS: RefCell<Vec<(i32, i32, usize, String)>> = RefCell::default(); // top, bottom, id, label
    static HOVER: Cell<usize> = Cell::new(0);
    static DONE: Cell<Option<usize>> = Cell::new(None);
    static GLASS: RefCell<Vec<u32>> = RefCell::default();
}

fn glyph(label: &str) -> &'static str {
    if label.starts_with("Update to ") || label.starts_with("Check ") || label == "Stop automatic checks" { return "\u{E895}"; }
    if label.starts_with("Add to ") { return "\u{E710}"; }
    match label {
        "New group…" => "\u{E8F4}", "Edit group…" => "\u{E70F}", "Remove from group" => "\u{E738}", "Ungroup" => "\u{E738}",
        "Open" => "\u{E8E5}", "Run as administrator" => "\u{E7EF}", "Cut" => "\u{E8C6}", "Copy" => "\u{E8C8}",
        "Paste" => "\u{E77F}", "Open file location" => "\u{E838}", "Properties" => "\u{E946}", "Delete" => "\u{E74D}",
        "Restore" => "\u{E7A7}", "Delete permanently" => "\u{E74D}", "Empty Recycle Bin" => "\u{E74D}",
        "New…" => "\u{E710}", "Folder" => "\u{E8B7}", "Text document" | "Rich text document" | "Word document" => "\u{E8A5}",
        "ZIP archive" => "\u{F012}", "Excel workbook" => "\u{E80A}", "PowerPoint presentation" => "\u{E786}",
        "Change font…" | "More fonts…" => "\u{E8D2}", "Show clock" | "Hide clock" => "\u{E823}",
        "Living scene…" | "Open scenes folder" => "\u{E91B}",
        "Background…" | "Picture…" => "\u{EB9F}", "Colour…" => "\u{E790}", "No background" => "\u{E738}",
        "Animation…" => "\u{E768}",
        "Depth effect…" => "\u{E81E}", "Remove depth effect" => "\u{E738}",
        "Settings" => "\u{E713}", "Live wallpaper" => "\u{E714}", "Stop wallpaper" => "\u{E71A}", "Transparent taskbar" | "Normal taskbar" => "\u{E7F4}",
        "Start with Windows" | "Faster sign-in" | "Instant start" => "\u{E768}", "Don't start with Windows" | "Normal sign-in" | "Normal start" => "\u{E711}", "Quit" => "\u{E7E8}", _ => "",
    }
}

unsafe fn draw(h: HWND) {
    let mut ps: PAINTSTRUCT = mem::zeroed();
    let dc = BeginPaint(h, &mut ps);
    let mut r: RECT = mem::zeroed();
    GetClientRect(h, &mut r);
    let d = scale();
    let p = |v: f32| (v * d) as i32;
    let c = Canvas::new(r.right, r.bottom);
    GLASS.with_borrow(|g| if !c.copy_from(g) { c.round(r, 0.0, 0x262229, 1.0); });
    ROWS.with_borrow(|rows| for (top, bottom, id, label) in rows {
        let (top, bottom) = (*top, *bottom);
        if *id == 0 && label != "-" {
            // A title such as the version number: dimmed and not clickable.
            c.text(&w(label), RECT { left: p(18.0), top: top + p(7.0), right: r.right - p(12.0), bottom }, 12.0 * d, 600, 0x00b0a8a8, DT_LEFT);
            continue;
        }
        if *id == 0 {
            c.round(RECT { left: p(14.0), top: (top + bottom) / 2, right: r.right - p(14.0), bottom: (top + bottom) / 2 + 1 }, 0.0, 0xffffff, 0.12);
            continue;
        }
        let danger = label == "Delete" || label == "Quit";
        if HOVER.get() == *id {
            c.round(RECT { left: p(6.0), top, right: r.right - p(6.0), bottom }, 8.0 * d, if danger { 0xff5a5a } else { 0x000000 }, if danger { 0.22 } else { 0.32 });
        }
        let color = if danger { 0x008a8aff } else { 0x00f4f0f0 };
        c.glyph(glyph(label), RECT { left: p(18.0), top: top + p(10.0), right: p(40.0), bottom }, 15.0 * d, color);
        c.text(&w(label), RECT { left: p(48.0), top: top + p(7.0), right: r.right - p(12.0), bottom }, 14.0 * d, 400, color, DT_LEFT);
    });
    BitBlt(dc, 0, 0, r.right, r.bottom, c.dc, 0, 0, SRCCOPY);
    EndPaint(h, &ps);
}

fn row_at(h: HWND, l: LPARAM) -> usize {
    let (x, y) = ((l & 0xffff) as i16 as i32, (l >> 16) as i16 as i32);
    let mut r: RECT = unsafe { mem::zeroed() };
    unsafe { GetClientRect(h, &mut r); }
    ROWS.with_borrow(|rows| rows.iter().find(|v| x >= 0 && x < r.right && y >= v.0 && y < v.1).map_or(0, |v| v.2))
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => draw(h),
        WM_MOUSEMOVE => {
            let id = row_at(h, lp);
            if HOVER.replace(id) != id { InvalidateRect(h, null(), 0); }
            SetCursor(LoadCursorW(null_mut(), if id > 0 { IDC_HAND } else { IDC_ARROW }));
        }
        // Capture means outside clicks arrive here too, so they never open an item underneath.
        WM_LBUTTONUP | WM_RBUTTONUP => DONE.set(Some(row_at(h, lp))),
        WM_KEYDOWN if wp as u16 == VK_ESCAPE => DONE.set(Some(0)),
        WM_CAPTURECHANGED => if DONE.get().is_none() { DONE.set(Some(0)) },
        _ => return DefWindowProcW(h, msg, wp, lp),
    }
    0
}

/// Shows a popup at the cursor and returns the chosen 1-based entry (0 = none). "-" is a separator.
pub unsafe fn popup(owner: HWND, entries: &[&str]) -> usize {
    if OPEN.swap(true, SeqCst) { return 0; }
    let d = scale();
    let p = |v: f32| (v * d) as i32;
    let (mut y, mut rows) = (p(6.0), Vec::new());
    for (i, e) in entries.iter().enumerate() {
        let sep = *e == "-";
        let height = p(if sep { 9.0 } else { 34.0 });
        let title = e.starts_with("FrostShelf ");
        rows.push((y, y + height, if sep || title { 0 } else { i + 1 }, e.to_string()));
        y += height;
    }
    ROWS.set(rows);
    HOVER.set(0);
    DONE.set(None);
    OUTSIDE.store(false, SeqCst);
    let (class, inst) = (w("FrostShelfMenu"), GetModuleHandleW(null()));
    let wc = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: class.as_ptr(), ..mem::zeroed() };
    RegisterClassW(&wc);
    let (width, height) = (p(250.0), y + p(6.0));
    let mut c: POINT = mem::zeroed();
    GetCursorPos(&mut c);
    let mut m: MONITORINFO = mem::zeroed();
    m.cbSize = mem::size_of::<MONITORINFO>() as u32;
    GetMonitorInfoW(MonitorFromPoint(c, MONITOR_DEFAULTTONEAREST), &mut m);
    let x = if c.x + width > m.rcWork.right { c.x - width } else { c.x };
    let y = if c.y + height > m.rcWork.bottom { c.y - height } else { c.y };
    // Read what is behind before the menu covers it.
    let style = Style { radius: 16.0 * d, bevel: 16.0 * d, luma: 70.0, pill: None };
    // The panel is hidden from screen capture, so over it the menu uses the panel's own picture.
    let under = crate::panel_under(x, y, width, height).map(|src| render_glass(&src, width as usize, height as usize, d, &style));
    GLASS.set(under.unwrap_or_else(|| Canvas::new(width, height).glass(x, y, d, &style, &mut 0).unwrap_or_default()));
    let h = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED, class.as_ptr(), null(), WS_POPUP,
        x, y, width, height, owner, null_mut(), inst, null());
    let round = DWMWCP_DONOTROUND; // the glass draws its own corners
    DwmSetWindowAttribute(h, DWMWA_WINDOW_CORNER_PREFERENCE as _, &round as *const _ as _, 4);
    SetWindowDisplayAffinity(h, crate::affinity()); // not part of the glass behind it
    SetLayeredWindowAttributes(h, 0, 0, LWA_ALPHA);
    SetWindowRgn(h, CreateRoundRectRgn(0, 0, width + 1, height + 1, p(32.0), p(32.0)), 0);
    ShowWindow(h, SW_SHOW);
    SetForegroundWindow(h);
    SetFocus(h);
    UpdateWindow(h);
    for step in 1..=16u32 { SetLayeredWindowAttributes(h, 0, (step * 248 / 16) as u8, LWA_ALPHA); DwmFlush(); }
    SetCapture(h);
    let mut msg: MSG = mem::zeroed();
    while DONE.get().is_none() {
        if GetMessageW(&mut msg, null_mut(), 0, 0) <= 0 { PostQuitMessage(0); break; }
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    let choice = DONE.get().unwrap_or(0);
    ReleaseCapture();
    // After a click elsewhere, leave the focus where the person put it.
    if !OUTSIDE.load(SeqCst) { SetForegroundWindow(owner); }
    DestroyWindow(h);
    GLASS.set(Vec::new());
    OPEN.store(false, SeqCst);
    choice
}

const FILES: u32 = 15; // CF_HDROP

pub unsafe fn has_files() -> bool { IsClipboardFormatAvailable(FILES) != 0 }

unsafe fn global(bytes: &[u8]) -> HANDLE {
    let g = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
    let p = GlobalLock(g) as *mut u8;
    if !p.is_null() { std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len()); GlobalUnlock(g); }
    g
}

/// Copy or cut a file the same way Explorer does, so it can be pasted anywhere.
pub unsafe fn to_clipboard(h: HWND, path: &[u16], cut: bool) {
    let mut data: Vec<u8> = [20u32, 0, 0, 0, 1].iter().flat_map(|v| v.to_le_bytes()).collect(); // DROPFILES, wide
    data.extend(path.iter().chain(Some(&0)).flat_map(|c| c.to_le_bytes()));
    if OpenClipboard(h) == 0 { return; }
    EmptyClipboard();
    SetClipboardData(FILES, global(&data));
    let effect: u32 = if cut { 2 } else { 1 };
    SetClipboardData(RegisterClipboardFormatW(w("Preferred DropEffect").as_ptr()), global(&effect.to_le_bytes()));
    CloseClipboard();
}

/// Pastes clipboard files into `folder` (None = the desktop) on a worker thread.
pub unsafe fn paste(h: HWND, folder: Option<Vec<u16>>, done: u32) {
    if OpenClipboard(h) == 0 { return; }
    let drop = GetClipboardData(FILES);
    let mut from = Vec::new();
    if !drop.is_null() {
        for i in 0..DragQueryFileW(drop as _, u32::MAX, null_mut(), 0) {
            let mut b = vec![0u16; 1024];
            let n = DragQueryFileW(drop as _, i, b.as_mut_ptr(), 1024) as usize;
            from.extend_from_slice(&b[..n + 1]);
        }
    }
    let mut cut = false;
    let e = GetClipboardData(RegisterClipboardFormatW(w("Preferred DropEffect").as_ptr()));
    if !e.is_null() {
        let p = GlobalLock(e) as *const u32;
        if !p.is_null() { cut = *p & 2 != 0; GlobalUnlock(e); }
    }
    CloseClipboard();
    let folder = folder.or_else(|| std::env::var("USERPROFILE").ok().map(|_| Vec::new()));
    let Some(mut to) = folder else { return };
    if from.is_empty() { return; }
    if to.is_empty() {
        let mut p = null_mut();
        if SHGetKnownFolderPath(&FOLDERID_Desktop, 0, null_mut(), &mut p) == 0 {
            to = (0..).map(|i| *p.add(i)).take_while(|&c| c != 0).collect();
            to.push(0);
        }
        CoTaskMemFree(p as _);
    }
    if to.is_empty() { return; }
    from.push(0);
    to.push(0);
    let h = h as isize;
    std::thread::spawn(move || unsafe {
        CoInitializeEx(null(), COINIT_APARTMENTTHREADED as _);
        let mut op: SHFILEOPSTRUCTW = mem::zeroed();
        op.wFunc = if cut { FO_MOVE } else { FO_COPY };
        op.pFrom = from.as_ptr();
        op.pTo = to.as_ptr();
        op.fFlags = (FOF_ALLOWUNDO | if cut { 0 } else { FOF_RENAMEONCOLLISION }) as _;
        SHFileOperationW(&mut op); // Windows shows progress and conflict dialogs
        CoUninitialize();
        PostMessageW(h as HWND, done, 0, 0);
    });
}

pub unsafe fn run(verb: &str, path: &[u16]) {
    let verb = w(verb);
    let mut i: SHELLEXECUTEINFOW = mem::zeroed();
    i.cbSize = mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    i.fMask = SEE_MASK_INVOKEIDLIST | SEE_MASK_NOASYNC;
    i.lpVerb = if verb.len() > 1 { verb.as_ptr() } else { null() };
    i.lpFile = path.as_ptr();
    i.nShow = SW_SHOWNORMAL as i32;
    ShellExecuteExW(&mut i); // Windows shows its own message if this fails
}

pub unsafe fn reveal(path: &[u16]) {
    let p = String::from_utf16_lossy(&path[..path.len() - 1]);
    ShellExecuteW(null_mut(), w("open").as_ptr(), w("explorer.exe").as_ptr(), w(&format!("/select,\"{p}\"")).as_ptr(), null(), SW_SHOWNORMAL);
}

/// Asks first, then moves to the Recycle Bin (never a silent permanent delete).
pub unsafe fn recycle(name: &[u16], path: &[u16]) {
    let text = format!("Move “{}” to the Recycle Bin?", String::from_utf16_lossy(&name[..name.len() - 1]));
    if MessageBoxW(null_mut(), w(&text).as_ptr(), w("FrostShelf").as_ptr(), MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2 | MB_TOPMOST) != IDYES { return; }
    let mut from = path.to_vec();
    from.push(0);
    let mut op: SHFILEOPSTRUCTW = mem::zeroed();
    op.wFunc = FO_DELETE;
    op.pFrom = from.as_ptr();
    op.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING) as _;
    SHFileOperationW(&mut op);
}
