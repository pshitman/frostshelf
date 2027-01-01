//! Live wallpaper from code: no video, no decoder, one tiny picture stretched up.
use crate::{render::Canvas, scenes, wallpaper};
use std::{mem, ptr::null_mut, sync::atomic::Ordering::SeqCst, time::Instant};
use windows_sys::Win32::{Foundation::*, Graphics::Gdi::*, System::SystemInformation::GetLocalTime, UI::WindowsAndMessaging::*};

/// The folder a scene editor writes into. The built-in scenes are copied there once.
pub fn folder() -> std::path::PathBuf {
    let dir = crate::config().with_file_name("scenes");
    let _ = std::fs::create_dir_all(&dir);
    for (name, text) in scenes::DEFAULTS {
        let file = dir.join(format!("{name}.scene"));
        if !file.exists() { let _ = std::fs::write(file, text); }
    }
    dir
}
pub fn names() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder()).into_iter().flatten().flatten().map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "scene"))
        .filter_map(|p| p.file_stem().map(|n| n.to_string_lossy().into_owned())).collect();
    names.sort();
    names.truncate(20);
    names
}
/// The layers of a scene and when its file last changed.
fn read(name: &str) -> (Vec<scenes::Layer>, Option<std::time::SystemTime>) {
    let file = folder().join(format!("{name}.scene"));
    let text = std::fs::read_to_string(&file).unwrap_or_else(|_| scenes::DEFAULTS[0].1.to_string());
    (scenes::parse(&text), std::fs::metadata(file).and_then(|m| m.modified()).ok())
}
unsafe fn hour() -> f32 {
    let mut t = mem::zeroed();
    GetLocalTime(&mut t);
    t.wHour as f32 + t.wMinute as f32 / 60.0 + t.wSecond as f32 / 3600.0
}

/// Runs on the wallpaper thread until another wallpaper replaces it.
pub unsafe fn run(mine: u32, scene: &str) {
    let canvas = Canvas::new(scenes::W as i32, scenes::H as i32);
    let pixels = std::slice::from_raw_parts_mut(canvas.px().as_mut_ptr(), scenes::W * scenes::H);
    let start = Instant::now();
    let (mut layers, mut stamp) = read(scene);
    let mut window: HWND = null_mut();
    let timer = SetTimer(null_mut(), 0, 80, None); // about 12 pictures a second
    let (mut ticks, mut shown) = (0u32, false);
    let mut msg: MSG = mem::zeroed();
    while wallpaper::GENERATION.load(SeqCst) == mine {
        if window.is_null() || IsWindow(window) == 0 {
            window = wallpaper::desktop_window();
            shown = false;
        }
        // Nothing is drawn while a full-screen program or the admin prompt hides it.
        if !window.is_null() && !wallpaper::secure_desktop() && (!shown || !wallpaper::covered()) {
            // About once a second: has the file been edited?
            if ticks % 12 == 0 && std::fs::metadata(folder().join(format!("{scene}.scene"))).and_then(|m| m.modified()).ok() != stamp {
                (layers, stamp) = read(scene);
            }
            scenes::draw(&layers, pixels, start.elapsed().as_secs_f32(), hour());
            let mut r: RECT = mem::zeroed();
            GetClientRect(window, &mut r);
            // Fill the screen without squashing: trim whichever side is too long.
            let (w, h) = (r.right.max(1), r.bottom.max(1));
            let (sw, sh) = (canvas.w.min(canvas.h * w / h), canvas.h.min(canvas.w * h / w));
            let dc = GetDC(window);
            SetStretchBltMode(dc, COLORONCOLOR); // keeps the pixels square and sharp
            StretchBlt(dc, 0, 0, w, h, canvas.dc, (canvas.w - sw) / 2, (canvas.h - sh) / 2, sw, sh, SRCCOPY);
            ReleaseDC(window, dc);
            if !shown { SetLayeredWindowAttributes(window, 0, 255, LWA_ALPHA); shown = true; }
        }
        ticks += 1;
        if ticks == 75 { wallpaper::forget_failures(); }
        loop {
            if GetMessageW(&mut msg, null_mut(), 0, 0) <= 0 { return; }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
            if msg.message == WM_TIMER && msg.hwnd.is_null() { break; }
        }
    }
    KillTimer(null_mut(), timer);
    if !window.is_null() { DestroyWindow(window); }
}

/// One frame at screen size, for the Windows wallpaper shown before the program starts.
pub unsafe fn still(scene: &str) -> (i32, i32, Vec<u8>) {
    let mut small = vec![0u32; scenes::W * scenes::H];
    scenes::draw(&read(scene).0, &mut small, 7.3, hour());
    let (w, h) = (GetSystemMetrics(SM_CXSCREEN) as usize, GetSystemMetrics(SM_CYSCREEN) as usize);
    let out = (0..w * h).flat_map(|i| small[(i / w) * scenes::H / h * scenes::W + (i % w) * scenes::W / w].to_le_bytes()).collect();
    (w as i32, h as i32, out)
}
