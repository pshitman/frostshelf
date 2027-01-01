//! Live wallpaper: a video behind the desktop icons, decoded by the GPU through
//! Windows' own player (MFPlay). Playback pauses while a window covers the desktop.
//! The video's first frame becomes the normal Windows wallpaper, so nothing jumps at sign-in.
use crate::{config, shell::w};
use std::{ffi::c_void, mem, ptr::{null, null_mut}, sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering::SeqCst}};
use windows_sys::Win32::System::{Memory::SetProcessWorkingSetSizeEx, Threading::GetCurrentProcess};
use windows_sys::{core::GUID, Win32::{Foundation::*, Graphics::Gdi::*, System::{Com::*, LibraryLoader::*, Registry::*, StationsAndDesktops::*, Threading::GetCurrentProcessId, SystemInformation::GetTickCount64},
    UI::{Controls::Dialogs::*, WindowsAndMessaging::*}}};

pub static POSITION: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
pub(crate) static GENERATION: AtomicU32 = AtomicU32::new(0);
static PLAYER: AtomicIsize = AtomicIsize::new(0);
static SCREEN_RATIO: AtomicU32 = AtomicU32::new(0); // width << 16 | height
static PAUSED: AtomicBool = AtomicBool::new(false);

/// Method `i` of a COM object.
unsafe fn method<T: Copy>(object: *mut c_void, i: usize) -> T {
    mem::transmute_copy(&*(*(object as *const *const usize)).add(i))
}
unsafe fn release(object: *mut c_void) {
    if !object.is_null() { method::<unsafe extern "system" fn(*mut c_void) -> u32>(object, 2)(object); }
}
type Call = unsafe extern "system" fn(*mut c_void) -> i32;

/// A function from a system DLL, looked up at run time.
unsafe fn function<T: Copy>(dll: &str, name: &[u8]) -> Option<T> {
    let module = LoadLibraryW(w(dll).as_ptr());
    if module.is_null() { return None; }
    GetProcAddress(module, name.as_ptr()).map(|f| mem::transmute_copy(&f))
}

fn saved(file: &str) -> Option<String> {
    std::fs::read_to_string(config().with_file_name(file)).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}
fn save(file: &str, text: &str) {
    let path = config().with_file_name(file);
    if let Some(dir) = path.parent() { let _ = std::fs::create_dir_all(dir); }
    let _ = std::fs::write(path, text);
}
pub fn active() -> bool { saved("wallpaper.txt").is_some() }

// ---- the player's event callback -------------------------------------------

#[repr(C)]
struct CallbackTable {
    query: unsafe extern "system" fn(*mut c_void, *const [u8; 16], *mut *mut c_void) -> i32,
    add: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    event: unsafe extern "system" fn(*mut c_void, *const EventHeader),
}
#[repr(C)]
struct EventHeader { kind: i32, result: i32, player: *mut c_void }
#[repr(C)]
struct Callback { table: &'static CallbackTable }

unsafe extern "system" fn query(this: *mut c_void, iid: *const [u8; 16], out: *mut *mut c_void) -> i32 {
    const UNKNOWN: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46];
    const CALLBACK: [u8; 16] = [0xfb, 0x8f, 0x6c, 0x76, 0xdb, 0x5f, 0xea, 0x4f, 0xa2, 0x8d, 0xb9, 0x12, 0x99, 0x6f, 0x51, 0xbd];
    let wanted = std::ptr::read_unaligned(iid);
    if wanted == UNKNOWN || wanted == CALLBACK { *out = this; 0 } else { *out = null_mut(); 0x8000_4002u32 as i32 }
}
unsafe extern "system" fn count(_: *mut c_void) -> u32 { 1 } // lives as long as the program

unsafe extern "system" fn event(_: *mut c_void, header: *const EventHeader) {
    let e = &*header;
    if e.player.is_null() || e.result < 0 { return; }
    match e.kind {
        6 => fill(e.player), // media item set: the video size is known now
        11 => { method::<Call>(e.player, 3)(e.player); } // ended: play again
        _ => {}
    }
}
static TABLE: CallbackTable = CallbackTable { query, add: count, release: count, event };
static CALLBACK: Callback = Callback { table: &TABLE };

/// Crops the video to the screen's shape, like the "Fill" wallpaper style.
unsafe fn fill(player: *mut c_void) {
    type Sizes = unsafe extern "system" fn(*mut c_void, *mut SIZE, *mut SIZE) -> i32;
    type Source = unsafe extern "system" fn(*mut c_void, *const [f32; 4]) -> i32;
    let (mut size, mut aspect): (SIZE, SIZE) = (mem::zeroed(), mem::zeroed());
    if method::<Sizes>(player, 25)(player, &mut size, &mut aspect) < 0 || size.cx <= 0 || size.cy <= 0 { return; }
    let screen = SCREEN_RATIO.load(SeqCst);
    let (sw, sh) = ((screen >> 16) as f32, (screen & 0xffff) as f32);
    if sw == 0.0 || sh == 0.0 { return; }
    let video = if aspect.cx > 0 && aspect.cy > 0 { aspect.cx as f32 / aspect.cy as f32 } else { size.cx as f32 / size.cy as f32 };
    let want = sw / sh;
    let (x, y) = if video > want { ((1.0 - want / video) / 2.0, 0.0) } else { (0.0, (1.0 - video / want) / 2.0) };
    method::<Source>(player, 27)(player, &[x, y, 1.0 - x, 1.0 - y]);
}

// ---- the window behind the icons -------------------------------------------

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = mem::zeroed();
            BeginPaint(h, &mut ps);
            let player = PLAYER.load(SeqCst) as *mut c_void;
            if !player.is_null() { method::<Call>(player, 32)(player); } // redraw the current frame
            EndPaint(h, &ps);
            0
        }
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

/// Creates a window between the wallpaper and the desktop icons. Null if Explorer is not ready.
pub(crate) unsafe fn desktop_window() -> HWND {
    let progman = FindWindowW(w("Progman").as_ptr(), null());
    if progman.is_null() { return null_mut(); }
    let mut result = 0;
    SendMessageTimeoutW(progman, 0x052C, 0xD, 1, SMTO_NORMAL, 1000, &mut result); // asks for the WorkerW layer
    let (view_class, worker) = (w("SHELLDLL_DefView"), w("WorkerW"));
    let view = FindWindowExW(progman, null_mut(), view_class.as_ptr(), null());
    // Windows 11 24H2 keeps the icons and the wallpaper layer inside Progman itself.
    let raised = GetWindowLongW(progman, GWL_EXSTYLE) as u32 & 0x0020_0000 != 0 && !view.is_null();
    let parent = if raised { progman } else {
        let mut top = null_mut();
        let mut found = null_mut();
        loop {
            top = FindWindowExW(null_mut(), top, null(), null());
            if top.is_null() { break; }
            if !FindWindowExW(top, null_mut(), view_class.as_ptr(), null()).is_null() {
                found = FindWindowExW(null_mut(), top, worker.as_ptr(), null());
                break;
            }
        }
        found
    };
    if parent.is_null() { return null_mut(); }
    let (class, inst) = (w("FrostShelfWallpaper"), GetModuleHandleW(null()));
    let wc = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: class.as_ptr(), ..mem::zeroed() };
    RegisterClassW(&wc);
    let (sw, sh) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
    SCREEN_RATIO.store((sw as u32) << 16 | sh as u32, SeqCst);
    let h = CreateWindowExW(WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, class.as_ptr(), null(), WS_POPUP,
        0, 0, sw, sh, null_mut(), null_mut(), inst, null());
    if h.is_null() { return h; }
    SetLayeredWindowAttributes(h, 0, 0, LWA_ALPHA);
    SetWindowLongPtrW(h, GWL_STYLE, WS_CHILD as isize);
    SetParent(h, parent);
    // The parent starts at the top-left of all monitors; the video goes on the main one.
    let (x, y) = (-GetSystemMetrics(SM_XVIRTUALSCREEN), -GetSystemMetrics(SM_YVIRTUALSCREEN));
    let after = if raised { view } else { HWND_TOP };
    SetWindowPos(h, after, x, y, sw, sh, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    h
}

unsafe fn create_player(window: HWND, path: &str) -> *mut c_void {
    type Create = unsafe extern "system" fn(*const u16, i32, u32, *const Callback, HWND, *mut *mut c_void) -> i32;
    type Flag = unsafe extern "system" fn(*mut c_void, i32) -> i32;
    let Some(create) = function::<Create>("mfplay.dll", b"MFPCreateMediaPlayer\0") else { return null_mut() };
    let mut player = null_mut();
    if create(w(path).as_ptr(), 1, 0, &CALLBACK, window, &mut player) < 0 { return null_mut(); }
    method::<Flag>(player, 24)(player, 1); // SetMute (23 is GetMute)
    player
}

/// The last window in front on the main monitor that was not one of ours.
static LAST_APP: AtomicIsize = AtomicIsize::new(0);

/// Windows that fill the screen without really hiding the desktop: cloaked or
/// click-through overlays and the shell's own surfaces, common right after sign-in.
unsafe fn not_an_app(f: HWND) -> bool {
    use windows_sys::Win32::Graphics::Dwm::DwmGetWindowAttribute;
    if f.is_null() { return false; }
    let mut cloaked = 0u32;
    DwmGetWindowAttribute(f, 14 /* DWMWA_CLOAKED */, &mut cloaked as *mut _ as _, 4);
    let mut class = [0u16; 64];
    let n = GetClassNameW(f, class.as_mut_ptr(), 64) as usize;
    let shell = ["Windows.UI.Core.CoreWindow", "XamlExplorerHostIslandWindow", "ForegroundStaging", "MultitaskingViewFrame", "LockScreenControllerProxyWindow"];
    cloaked != 0 || GetWindowLongW(f, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT != 0
        || shell.contains(&String::from_utf16_lossy(&class[..n]).as_str())
}

/// True while a maximised or full-screen window hides the main desktop.
/// Opening our own panel or working on another monitor does not change the answer,
/// so the video stays frozen while a game is still open on the main one.
pub(crate) unsafe fn covered() -> bool {
    let mut f = GetForegroundWindow();
    let mut process = 0;
    GetWindowThreadProcessId(f, &mut process);
    let primary = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
    if f.is_null() || not_an_app(f) || process == GetCurrentProcessId() || MonitorFromWindow(f, MONITOR_DEFAULTTONEAREST) != primary {
        f = LAST_APP.load(SeqCst) as HWND;
    } else {
        LAST_APP.store(f as isize, SeqCst);
    }
    // Alt+Tab minimises a full-screen game; a closed one is no longer visible.
    if f.is_null() || f == GetShellWindow() || IsWindowVisible(f) == 0 || IsIconic(f) != 0 || not_an_app(f) { return false; }
    let mut class = [0u16; 32];
    let n = GetClassNameW(f, class.as_mut_ptr(), 32) as usize;
    if ["Progman", "WorkerW", "FrostShelf", "Shell_TrayWnd"].contains(&String::from_utf16_lossy(&class[..n]).as_str()) { return false; }
    let mut m: MONITORINFO = mem::zeroed();
    m.cbSize = mem::size_of::<MONITORINFO>() as u32;
    GetMonitorInfoW(MonitorFromWindow(f, MONITOR_DEFAULTTONEAREST), &mut m);
    let s = m.rcMonitor;
    if s.left != 0 || s.top != 0 { return false; } // on another monitor
    let mut r: RECT = mem::zeroed();
    GetWindowRect(f, &mut r);
    IsZoomed(f) != 0 || (r.left <= s.left && r.top <= s.top && r.right >= s.right && r.bottom >= s.bottom)
}

/// Plays on its own thread until a newer call replaces it.
fn play(path: String) {
    let mine = GENERATION.fetch_add(1, SeqCst) + 1;
    std::thread::spawn(move || unsafe {
        if let Some(scene) = path.strip_prefix("pixel:") { crate::pixel::run(mine, scene); return; }
        CoInitializeEx(null(), COINIT_APARTMENTTHREADED as _);
        let (mut window, mut player): (HWND, *mut c_void) = (null_mut(), null_mut());
        let timer = SetTimer(null_mut(), 0, 40, None);
        let mut ticks = 0;
        // Set after the secure desktop: (when we came back, position then).
        let (mut away, mut back): (bool, Option<(std::time::Instant, i64)>) = (false, None);
        // The new window is waiting for real frames, then fading in.
        let mut waiting: Option<std::time::Instant> = None;
        let mut fade: Option<std::time::Instant> = None;
        // While nobody can see the video, its idle memory goes back to Windows.
        let mut hidden_since: Option<std::time::Instant> = None;
        let mut msg: MSG = mem::zeroed();
        while GENERATION.load(SeqCst) == mine {
            // Also recreates everything after Explorer restarts.
            if window.is_null() || IsWindow(window) == 0 {
                shut(&mut player);
                window = desktop_window();
                if !window.is_null() {
                    player = create_player(window, &path);
                    PLAYER.store(player as isize, SeqCst);
                    PAUSED.store(false, SeqCst);
                    waiting = Some(std::time::Instant::now());
                    fade = None;
                }
            }
            if !player.is_null() && secure_desktop() {
                if !away { method::<Call>(player, 4)(player); } // pause while we cannot draw
                away = true;
            } else if !player.is_null() {
                let hide = covered();
                if away {
                    // Back again: play, and seek in place so a fresh frame is decoded at once.
                    away = false;
                    let at = position(player);
                    method::<Call>(player, 3)(player);
                    if at >= 0 { seek(player, at); }
                    back = Some((std::time::Instant::now(), at));
                }
                // Still stuck shortly afterwards: the video device was lost, so start a new player.
                if let Some((since, at)) = back {
                    if since.elapsed().as_millis() > 600 {
                        back = None;
                        if !hide && (position(player) - at).abs() < 1_000_000 {
                            shut(&mut player);
                            player = create_player(window, &path);
                            PLAYER.store(player as isize, SeqCst);
                        }
                    }
                }
                // Pause is repeated: the first one can arrive before the video has opened.
                let changed = hide != PAUSED.load(SeqCst);
                // Each Pause raises a player event, which wakes this loop: never repeat it non-stop.
                if hide { if changed || ticks % 20 == 0 { method::<Call>(player, 4)(player); } }
                else if PAUSED.load(SeqCst) { method::<Call>(player, 3)(player); }
                PAUSED.store(hide, SeqCst);
                if !player.is_null() { POSITION.store(position(player), SeqCst); }
                if !hide { hidden_since = None; }
                else if hidden_since.get_or_insert_with(std::time::Instant::now).elapsed().as_secs() >= 5 {
                    // Trim the working set now and again each minute. Nothing is closed,
                    // so playback continues the moment the desktop is visible again.
                    SetProcessWorkingSetSizeEx(GetCurrentProcess(), usize::MAX, usize::MAX, 0);
                    hidden_since = std::time::Instant::now().checked_add(std::time::Duration::from_secs(55));
                }
                if changed { SetTimer(null_mut(), timer, if hide { 50 } else { 40 }, None); }
                if !hide && !player.is_null() {
                    rewind_near_end(player);
                    // Still invisible: wait for the first clean frames (longer right after
                    // Windows starts), then fade in. Never seek back: where the window
                    // cannot be made invisible that showed the start of the video twice.
                    if let Some(since) = waiting {
                        let clean = if GetTickCount64() < 180_000 { 10_000_000 } else { 3_000_000 };
                        if position(player) >= clean || since.elapsed().as_secs() >= 5 {
                            waiting = None;
                            fade = Some(std::time::Instant::now());
                        }
                    }
                }
            }
            if let Some(start) = fade {
                let t = (start.elapsed().as_secs_f32() / 0.4).min(1.0);
                SetLayeredWindowAttributes(window, 0, (t * 255.0) as u8, LWA_ALPHA);
                if t >= 1.0 { fade = None; }
            }
            // Ran for several seconds without crashing: forget earlier failures.
            ticks += 1;
            if ticks == 150 { forget_failures(); }
            let mut quit = false;
            loop {
                if GetMessageW(&mut msg, null_mut(), 0, 0) <= 0 { quit = true; break; }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
                if msg.message == WM_TIMER && msg.hwnd.is_null() { break; }
            }
            if quit { break; }
        }
        KillTimer(null_mut(), timer);
        shut(&mut player);
        if !window.is_null() { DestroyWindow(window); }
        CoUninitialize();
    });
}

/// Seeks to the start during the last 150 ms. Seeking keeps the current frame on
/// screen, while restarting an ended video shows black first.
unsafe fn rewind_near_end(player: *mut c_void) {
    #[repr(C)]
    struct Time { vt: u16, reserved: [u16; 3], value: i64, spare: u64 }
    type Get = unsafe extern "system" fn(*mut c_void, *const GUID, *mut Time) -> i32;
    type Set = unsafe extern "system" fn(*mut c_void, *const GUID, *const Time) -> i32;
    let unit = GUID::from_u128(0); // 100 ns units
    let mut now = Time { vt: 0, reserved: [0; 3], value: 0, spare: 0 };
    let mut length = Time { vt: 0, reserved: [0; 3], value: 0, spare: 0 };
    if method::<Get>(player, 8)(player, &unit, &mut now) < 0 || method::<Get>(player, 9)(player, &unit, &mut length) < 0 { return; }
    // Very short clips and unknown lengths are left to the "ended" event.
    if length.value > 10_000_000 && now.value >= length.value - 1_500_000 {
        let start = Time { vt: 20 /* VT_I8 */, reserved: [0; 3], value: 0, spare: 0 };
        method::<Set>(player, 7)(player, &unit, &start);
    }
}

/// True while Windows shows the admin prompt or the lock screen.
pub(crate) unsafe fn secure_desktop() -> bool {
    let desktop = OpenInputDesktop(0, 0, 0x0100 /* DESKTOP_SWITCHDESKTOP */);
    if desktop.is_null() { return true; }
    CloseDesktop(desktop);
    false
}

#[repr(C)]
struct Position { vt: u16, reserved: [u16; 3], value: i64, spare: u64 }

unsafe fn position(player: *mut c_void) -> i64 {
    type Get = unsafe extern "system" fn(*mut c_void, *const GUID, *mut Position) -> i32;
    let mut p = Position { vt: 0, reserved: [0; 3], value: 0, spare: 0 };
    if method::<Get>(player, 8)(player, &GUID::from_u128(0), &mut p) < 0 { -1 } else { p.value }
}

unsafe fn seek(player: *mut c_void, value: i64) {
    type Set = unsafe extern "system" fn(*mut c_void, *const GUID, *const Position) -> i32;
    let p = Position { vt: 20 /* VT_I8 */, reserved: [0; 3], value, spare: 0 };
    method::<Set>(player, 7)(player, &GUID::from_u128(0), &p);
}

unsafe fn shut(player: &mut *mut c_void) {
    if player.is_null() { return; }
    PLAYER.store(0, SeqCst);
    method::<Call>(*player, 38)(*player); // Shutdown
    release(*player);
    *player = null_mut();
}

pub(crate) fn forget_failures() { let _ = std::fs::remove_file(config().with_file_name("starting.txt")); }

/// Called at program start. A video that took the program down twice is not
/// tried again, so it cannot cause a crash at every sign-in.
pub fn resume() {
    let Some(path) = saved("wallpaper.txt") else { return };
    let failures: u32 = saved("starting.txt").and_then(|t| t.parse().ok()).unwrap_or(0);
    if failures >= 2 {
        let _ = std::fs::remove_file(config().with_file_name("wallpaper.txt"));
        forget_failures();
        return;
    }
    save("starting.txt", &(failures + 1).to_string());
    play(path.clone());
    make_still(path, false);
}

// ---- the still picture used before the program starts ----------------------

/// Decodes the first video frame with Media Foundation: width, height, top-down BGRA.
unsafe fn first_frame(path: &str) -> Option<(i32, i32, Vec<u8>)> {
    type Startup = unsafe extern "system" fn(u32, u32) -> i32;
    type Attributes = unsafe extern "system" fn(*mut *mut c_void, u32) -> i32;
    type MediaType = unsafe extern "system" fn(*mut *mut c_void) -> i32;
    type Reader = unsafe extern "system" fn(*const u16, *mut c_void, *mut *mut c_void) -> i32;
    type SetNumber = unsafe extern "system" fn(*mut c_void, *const GUID, u32) -> i32;
    type SetGuid = unsafe extern "system" fn(*mut c_void, *const GUID, *const GUID) -> i32;
    type Get32 = unsafe extern "system" fn(*mut c_void, *const GUID, *mut u32) -> i32;
    type Get64 = unsafe extern "system" fn(*mut c_void, *const GUID, *mut u64) -> i32;
    type GetBlob = unsafe extern "system" fn(*mut c_void, *const GUID, *mut u8, u32, *mut u32) -> i32;
    type SetType = unsafe extern "system" fn(*mut c_void, u32, *const u32, *mut c_void) -> i32;
    type GetType = unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32;
    type Read = unsafe extern "system" fn(*mut c_void, u32, u32, *mut u32, *mut u32, *mut i64, *mut *mut c_void) -> i32;
    type Buffer = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32;
    type Lock = unsafe extern "system" fn(*mut c_void, *mut *mut u8, *mut u32, *mut u32) -> i32;
    const VIDEO: u32 = 0xffff_fffc; // the first video stream
    function::<Startup>("mfplat.dll", b"MFStartup\0")?(0x0002_0070, 0);
    let (mut options, mut wanted, mut reader) = (null_mut(), null_mut(), null_mut());
    function::<Attributes>("mfplat.dll", b"MFCreateAttributes\0")?(&mut options, 1);
    function::<MediaType>("mfplat.dll", b"MFCreateMediaType\0")?(&mut wanted);
    if options.is_null() || wanted.is_null() { return None; }
    // Let Media Foundation convert to RGB.
    method::<SetNumber>(options, 21)(options, &GUID::from_u128(0xfb394f3d_ccf1_42ee_bbb3_f9b845d5681d), 1);
    let major = GUID::from_u128(0x48eba18e_f8c9_4687_bf11_0a74c9f96a8f);
    let subtype = GUID::from_u128(0xf7e34c9a_42e8_4714_b74b_cb29d72c35e5);
    method::<SetGuid>(wanted, 24)(wanted, &major, &GUID::from_u128(0x73646976_0000_0010_8000_00aa00389b71));
    method::<SetGuid>(wanted, 24)(wanted, &subtype, &GUID::from_u128(0x00000016_0000_0010_8000_00aa00389b71));
    let create = function::<Reader>("mfreadwrite.dll", b"MFCreateSourceReaderFromURL\0")?;
    let mut result = None;
    if create(w(path).as_ptr(), options, &mut reader) >= 0 && method::<SetType>(reader, 7)(reader, VIDEO, null(), wanted) >= 0 {
        // Skip the dark frames many videos fade in from: keep the brightest seen.
        let mut best = 0;
        for _ in 0..150 {
            let (mut index, mut flags, mut time, mut sample) = (0, 0, 0, null_mut());
            if method::<Read>(reader, 9)(reader, VIDEO, 0, &mut index, &mut flags, &mut time, &mut sample) < 0 || flags & 2 != 0 { release(sample); break; }
            if sample.is_null() { continue; }
            // Asked after reading: the decoder may change the frame size on the first sample.
            let mut actual = null_mut();
            let (mut size, mut stride) = (0u64, 0u32);
            let mut area = None;
            if method::<GetType>(reader, 6)(reader, VIDEO, &mut actual) >= 0 {
                method::<Get64>(actual, 8)(actual, &GUID::from_u128(0x1652c33d_d6b2_4012_b834_72030849a37d), &mut size);
                method::<Get32>(actual, 7)(actual, &GUID::from_u128(0x644b4e48_1e02_4516_b0eb_c01ca9d49ac6), &mut stride);
                // MF_MT_MINIMUM_DISPLAY_APERTURE: the part of the frame meant to be seen.
                let mut blob = [0u8; 16];
                let mut got = 0;
                if method::<GetBlob>(actual, 15)(actual, &GUID::from_u128(0xd7388766_18fe_48c6_a177_ee894867c8c4), blob.as_mut_ptr(), 16, &mut got) >= 0 && got == 16 {
                    let short = |i: usize| i16::from_le_bytes([blob[i], blob[i + 1]]).max(0) as usize;
                    let long = |i: usize| i32::from_le_bytes([blob[i], blob[i + 1], blob[i + 2], blob[i + 3]]).max(0) as usize;
                    area = Some((short(2), short(6), long(8), long(12)));
                }
                release(actual);
            }
            let (width, height) = ((size >> 32) as usize, (size & 0xffff_ffff) as usize);
            let mut buffer = null_mut();
            if width > 0 && height > 0 && width <= 8192 && height <= 8192
                && method::<Buffer>(sample, 41)(sample, &mut buffer) >= 0 {
                let (mut data, mut most, mut length) = (null_mut(), 0, 0);
                if method::<Lock>(buffer, 3)(buffer, &mut data, &mut most, &mut length) >= 0 {
                    // The row length comes from the format. Dividing the buffer by the height
                    // is wrong when the decoder pads rows (1080 stored as 1088).
                    let pitch = (stride as i32).unsigned_abs() as usize;
                    let row = if pitch >= width * 4 && pitch * height <= length as usize { pitch } else { width * 4 };
                    if row * height <= length as usize {
                        let all = std::slice::from_raw_parts(data, length as usize);
                        let light = all.iter().step_by(397).map(|&v| v as u64).sum::<u64>() / (all.len() / 397 + 1) as u64;
                        if result.is_none() || light > best {
                            best = light;
                            let mut out = Vec::with_capacity(width * height * 4);
                            for y in 0..height {
                                let y = if (stride as i32) < 0 { height - 1 - y } else { y };
                                out.extend_from_slice(&all[y * row..][..width * 4]);
                            }
                            result = Some(visible(out, width, height, area));
                        }
                    }
                    method::<Call>(buffer, 4)(buffer);
                }
                release(buffer);
            }
            release(sample);
            if best > 60 { break; }
        }
    }
    release(reader);
    release(wanted);
    release(options);
    result
}

/// Cuts off what the decoder adds around the picture. It works in blocks of 16
/// rows (1080 is stored as 1088), and the extra ones show up as a green line.
fn visible(bgra: Vec<u8>, width: usize, height: usize, area: Option<(usize, usize, usize, usize)>) -> (i32, i32, Vec<u8>) {
    let (x, y, w, mut h) = area.filter(|&(x, y, w, h)| w > 0 && h > 0 && x + w <= width && y + h <= height)
        .unwrap_or((0, 0, width, height));
    if w == 1920 && h == 1088 { h = 1080; }
    let pixel = |col: usize, row: usize| &bgra[((y + row) * width + x + col) * 4..][..3];
    let green = |row: usize| (0..w).step_by(8).all(|col| { let p = pixel(col, row); p[0] < 40 && p[2] < 40 && p[1] > 60 && p[1] < 180 });
    let lowest = h.saturating_sub(16);
    while h > lowest.max(4) && green(h - 1) { h -= 1; }
    // The last two rows can still be tinted by their neighbours below.
    if h > 4 { h -= 2; }
    let mut out = Vec::with_capacity(w * h * 4);
    for row in y..y + h { out.extend_from_slice(&bgra[(row * width + x) * 4..][..w * 4]); }
    (w as i32, h as i32, out)
}

fn bitmap_file(width: i32, height: i32, bgra: &[u8]) -> Vec<u8> {
    let mut out = b"BM".to_vec();
    for v in [54 + bgra.len() as u32, 0, 54, 40, width as u32, (-height) as u32] { out.extend(v.to_le_bytes()); }
    out.extend([1u8, 0, 32, 0]);
    out.extend([0u8; 24]);
    out.extend_from_slice(bgra);
    out
}

const DESKTOP_KEY: &str = "Control Panel\\Desktop";

unsafe fn read_text(key: &str, name: &str) -> String {
    let mut buffer = [0u16; 520];
    let mut bytes = mem::size_of_val(&buffer) as u32;
    if RegGetValueW(HKEY_CURRENT_USER, w(key).as_ptr(), w(name).as_ptr(), RRF_RT_REG_SZ, null_mut(), buffer.as_mut_ptr() as _, &mut bytes) != 0 { return String::new(); }
    String::from_utf16_lossy(&buffer[..(bytes as usize / 2).saturating_sub(1)])
}
unsafe fn write_text(key: &str, name: &str, value: &str) {
    let value = w(value);
    RegSetKeyValueW(HKEY_CURRENT_USER, w(key).as_ptr(), w(name).as_ptr(), REG_SZ, value.as_ptr() as _, value.len() as u32 * 2);
}
unsafe fn set_still(path: &str, style: &str) {
    write_text(DESKTOP_KEY, "WallpaperStyle", style);
    write_text(DESKTOP_KEY, "TileWallpaper", "0");
    let mut p = w(path);
    SystemParametersInfoW(SPI_SETDESKWALLPAPER, 0, p.as_mut_ptr() as _, SPIF_UPDATEINIFILE | SPIF_SENDCHANGE);
}

/// Asks for a video and makes it the wallpaper.
pub unsafe fn choose() {
    let filter: Vec<u16> = "Videos\0*.mp4;*.m4v;*.mov;*.wmv;*.avi;*.mkv;*.webm\0\0".encode_utf16().collect();
    let mut file = [0u16; 1024];
    let mut o: OPENFILENAMEW = mem::zeroed();
    o.lStructSize = mem::size_of::<OPENFILENAMEW>() as u32;
    o.lpstrFilter = filter.as_ptr();
    o.lpstrFile = file.as_mut_ptr();
    o.nMaxFile = file.len() as u32;
    o.Flags = OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR | OFN_EXPLORER;
    if GetOpenFileNameW(&mut o) == 0 { return; }
    let path = String::from_utf16_lossy(&file[..file.iter().position(|&c| c == 0).unwrap_or(0)]);
    start(path);
}

/// Switches to a video file or to a "pixel:..." scene.
pub unsafe fn start(path: String) {
    // Remember what was there before, once, so "Stop" can put it back.
    if !active() {
        save("previous.txt", &format!("{}\n{}", read_text(DESKTOP_KEY, "WallpaperStyle"), read_text(DESKTOP_KEY, "Wallpaper")));
    }
    save("wallpaper.txt", &path);
    save("starting.txt", "1");
    // Changing the Windows wallpaper can rebuild the layer the video lives in,
    // so the video starts only after that is done.
    make_still(path, true);
}

/// Decoding and applying the still picture can take a moment, so not on the UI thread.
fn make_still(path: String, then_play: bool) {
    std::thread::spawn(move || unsafe {
        let still = config().with_file_name("wallpaper.bmp");
        // The number changes when the picture is made differently, so old ones are redone.
        let mark = format!("2|{path}");
        if still.exists() && saved("still.txt").as_deref() == Some(mark.as_str()) {
            if then_play { play(path); }
            return;
        }
        CoInitializeEx(null(), 0 /* multithreaded */);
        let frame = match path.strip_prefix("pixel:") {
            Some(scene) => Some(crate::pixel::still(scene)),
            None => first_frame(&path),
        };
        if let Some((width, height, pixels)) = frame {
            if std::fs::write(&still, bitmap_file(width, height, &pixels)).is_ok() {
                set_still(&still.to_string_lossy(), "10"); // fill
                save("still.txt", &mark);
            }
        }
        CoUninitialize();
        // Not if another video was chosen, or the wallpaper stopped, meanwhile.
        if then_play && saved("wallpaper.txt").as_deref() == Some(path.as_str()) { play(path); }
    });
}

pub unsafe fn stop() {
    GENERATION.fetch_add(1, SeqCst);
    let _ = std::fs::remove_file(config().with_file_name("wallpaper.txt"));
    let _ = std::fs::remove_file(config().with_file_name("still.txt"));
    if let Some(old) = std::fs::read_to_string(config().with_file_name("previous.txt")).ok() {
        let (style, path) = old.split_once('\n').unwrap_or(("10", ""));
        set_still(path.trim(), style.trim());
    }
}
