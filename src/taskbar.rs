//! See-through Windows taskbar. Off by default; the choice is remembered.
use crate::{config, shell::w};
use std::{cell::Cell, mem, ptr::{null, null_mut}, sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering::SeqCst}, time::Instant};
use windows_sys::core::GUID;
use windows_sys::Win32::{Foundation::{CloseHandle, HWND}, System::{LibraryLoader::*, Registry::*, Threading::CreateEventW}, UI::WindowsAndMessaging::*};

pub const TIMER: usize = 3;
static ON: AtomicBool = AtomicBool::new(false);
/// The named event the DLL inside Explorer looks for.
static EVENT: AtomicIsize = AtomicIsize::new(0);
static INJECTED: AtomicU32 = AtomicU32::new(0); // Explorer's process id
static BUSY: AtomicBool = AtomicBool::new(false);
thread_local! { static TRIED: Cell<Option<Instant>> = Cell::new(None); }
/// Must match CLSID in tap/src/lib.rs.
const CLSID: u128 = 0x7b1f3c52_9a0e_4d8b_a6c4_2e5d91f0b7a3;
type Initialize = unsafe extern "system" fn(*const u16, u32, *const u16, *const u16, GUID, *const u16) -> i32;

fn dll() -> Option<std::path::PathBuf> {
    let path = std::env::current_exe().ok()?.with_file_name("frostshelf_tap.dll");
    path.is_file().then_some(path)
}

unsafe fn signal(on: bool) {
    let old = EVENT.swap(0, SeqCst);
    if old != 0 { CloseHandle(old as _); }
    if on { EVENT.store(CreateEventW(null(), 1, 0, w("Local\\FrostShelfClearTaskbar").as_ptr()) as isize, SeqCst); }
}

/// Loads the DLL into the Explorer that owns the taskbar, once per Explorer process.
unsafe fn inject() {
    let mut pid = 0;
    GetWindowThreadProcessId(FindWindowW(w("Shell_TrayWnd").as_ptr(), null()), &mut pid);
    if pid == 0 || pid == INJECTED.load(SeqCst) || TRIED.get().is_some_and(|t| t.elapsed().as_millis() < 100) { return; }
    let Some(path) = dll() else { return };
    if BUSY.swap(true, SeqCst) { return; }
    TRIED.set(Some(Instant::now()));
    // Windows may take a while to answer, so not on the UI thread.
    std::thread::spawn(move || unsafe {
        let xaml = LoadLibraryExW(w("Windows.UI.Xaml.dll").as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        if let Some(f) = GetProcAddress(xaml, b"InitializeXamlDiagnosticsEx\0".as_ptr()) {
            let f: Initialize = mem::transmute(f);
            let path = w(&path.to_string_lossy());
            // Each connection needs a free name; "not found" means this one is taken.
            for i in 1..=32 {
                let hr = f(w(&format!("VisualDiagConnection{i}")).as_ptr(), pid, null(), path.as_ptr(), GUID::from_u128(CLSID), null());
                if hr >= 0 { INJECTED.store(pid, SeqCst); }
                if hr != 0x8007_0490u32 as i32 { break; }
            }
        }
        BUSY.store(false, SeqCst);
    });
}

#[repr(C)]
struct Accent { state: u32, flags: u32, color: u32, animation: u32 }
#[repr(C)]
struct Data { attribute: u32, data: *mut Accent, size: usize }
type SetAttribute = unsafe extern "system" fn(HWND, *mut Data) -> i32;

fn flag() -> std::path::PathBuf { config().with_file_name("taskbar.txt") }
fn saved() -> bool { std::fs::read_to_string(flag()).is_ok_and(|t| t == "1") }
pub fn enabled() -> bool { ON.load(SeqCst) }

/// Windows 11 22H2 and later draw the taskbar themselves and ignore the accent setting.
unsafe fn new_taskbar() -> bool {
    let mut text = [0u16; 16];
    let mut bytes = mem::size_of_val(&text) as u32;
    let ok = RegGetValueW(HKEY_LOCAL_MACHINE, w("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion").as_ptr(),
        w("CurrentBuildNumber").as_ptr(), RRF_RT_REG_SZ, null_mut(), text.as_mut_ptr() as _, &mut bytes) == 0;
    ok && String::from_utf16_lossy(&text).trim_end_matches('\0').parse::<u32>().is_ok_and(|b| b >= 22621)
}

/// The main taskbar and the ones on other monitors.
unsafe fn bars() -> Vec<HWND> {
    let mut found = Vec::new();
    for class in ["Shell_TrayWnd", "Shell_SecondaryTrayWnd"] {
        let (class, mut h) = (w(class), null_mut());
        loop {
            h = FindWindowExW(null_mut(), h, class.as_ptr(), null());
            if h.is_null() { break; }
            found.push(h);
        }
    }
    found
}

unsafe fn set(clear: bool) {
    if new_taskbar() {
        signal(clear);
        if clear { inject(); }
        // The previous version faded the whole taskbar; undo that.
        for h in bars() {
            if GetWindowLongPtrW(h, GWL_EXSTYLE) & WS_EX_LAYERED as isize != 0 { SetLayeredWindowAttributes(h, 0, 255, LWA_ALPHA); }
        }
        return;
    }
    let Some(f) = GetProcAddress(GetModuleHandleW(w("user32.dll").as_ptr()), b"SetWindowCompositionAttribute\0".as_ptr()) else { return };
    let f: SetAttribute = mem::transmute(f);
    for h in bars() {
        // 2 = transparent gradient with a fully clear colour, 0 = Windows' default.
        let mut accent = Accent { state: if clear { 2 } else { 0 }, flags: 2, color: 0, animation: 0 };
        let mut data = Data { attribute: 19, data: &mut accent, size: mem::size_of::<Accent>() };
        f(h, &mut data);
        if !clear { SendMessageTimeoutW(h, WM_DWMCOMPOSITIONCHANGED, 1, 0, SMTO_ABORTIFHUNG, 200, null_mut()); }
    }
}

/// Explorer keeps resetting the taskbar, so it is applied again on a timer.
pub unsafe fn refresh() {
    if !enabled() { return; }
    if new_taskbar() { inject(); } else { set(true); }
}

unsafe fn start(owner: HWND) {
    ON.store(true, SeqCst);
    SetTimer(owner, TIMER, 200, None);
    set(true);
}

/// First thing at start: a thread of its own watches for the taskbar and clears it
/// the moment it exists, without waiting for the rest of the program.
pub unsafe fn early() {
    if !saved() { return; }
    ON.store(true, SeqCst);
    set(true);
    std::thread::spawn(|| unsafe {
        // Every 50 ms for at most a minute; the ordinary timer takes over meanwhile.
        for _ in 0..1200 {
            if !ON.load(SeqCst) { break; }
            if new_taskbar() {
                if INJECTED.load(SeqCst) != 0 { break; }
                inject();
            } else if !bars().is_empty() {
                set(true);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    });
}

pub unsafe fn resume(owner: HWND) { if saved() { start(owner); } }

pub unsafe fn toggle(owner: HWND) {
    let on = !enabled();
    if let Some(dir) = flag().parent() { let _ = std::fs::create_dir_all(dir); }
    let _ = std::fs::write(flag(), if on { "1" } else { "0" });
    if on && new_taskbar() && dll().is_none() {
        MessageBoxW(null_mut(), w("frostshelf_tap.dll is missing. Keep it in the same folder as frostshelf.exe.").as_ptr(), w("FrostShelf").as_ptr(), MB_ICONWARNING | MB_TOPMOST);
    }
    if on { start(owner); } else { ON.store(false, SeqCst); KillTimer(owner, TIMER); set(false); }
}

/// On quit, after a crash and for `--restore`. Leaves the taskbar alone if the feature was never on.
pub unsafe fn restore() {
    ON.store(false, SeqCst);
    if saved() { set(false); }
}
