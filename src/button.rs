//! The floating button: its own window, draggable, position remembered.
use crate::{config, render::Canvas, scale, shell::w, TOGGLE};
use std::{cell::Cell, mem, ptr::{null, null_mut}};
use windows_sys::Win32::{Foundation::*, Graphics::{Dwm::DwmFlush, Gdi::*}, System::LibraryLoader::GetModuleHandleW,
    UI::{Input::KeyboardAndMouse::*, Shell::SHQueryUserNotificationState, WindowsAndMessaging::*}};

// Press: cursor x, y, window x, y, and whether it turned into a drag.
thread_local!(static PRESS: Cell<Option<(i32, i32, i32, i32, bool)>> = Cell::new(None));

pub unsafe fn create(owner: HWND) -> HWND {
    let class = w("FrostShelfButton");
    let inst = GetModuleHandleW(null());
    let wc = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, hCursor: LoadCursorW(null_mut(), IDC_HAND),
        lpszClassName: class.as_ptr(), ..mem::zeroed() };
    RegisterClassW(&wc);
    let side = (56.0 * scale()) as i32;
    let mut r: RECT = mem::zeroed();
    SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut r as *mut _ as _, 0);
    let saved = std::fs::read_to_string(config().with_file_name("button.txt")).ok()
        .and_then(|t| { let (x, y) = t.trim().split_once(' ')?; Some((x.parse::<i32>().ok()?, y.parse::<i32>().ok()?)) });
    let (mut x, mut y) = saved.unwrap_or((r.right - side - 24, r.bottom - side - 24));
    // Keep it reachable if the monitor setup changed.
    let (vx, vy) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
    x = x.clamp(vx, vx + GetSystemMetrics(SM_CXVIRTUALSCREEN) - side);
    y = y.clamp(vy, vy + GetSystemMetrics(SM_CYVIRTUALSCREEN) - side);
    let h = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_NOACTIVATE, class.as_ptr(), class.as_ptr(),
        WS_POPUP, x, y, side, side, owner, null_mut(), inst, null());
    render(h, 0.0, 1.0);
    ShowWindow(h, SW_SHOWNOACTIVATE);
    snap(h);
    SetTimer(h, 1, 700, None);
    h
}

/// Per-pixel alpha, so the rounded corners are smooth. `glass` turns the dark
/// button into clear glass (0 to 1); `opacity` fades the whole button.
pub unsafe fn render(h: HWND, glass: f32, opacity: f32) {
    let d = scale();
    let side = (56.0 * d) as i32;
    let canvas = Canvas::new(side, side);
    canvas.button(d);
    GdiFlush();
    let (radius, half) = (side as f32 / 4.0, side as f32 / 2.0);
    let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
    for (i, p) in canvas.px().iter_mut().enumerate() {
        let (x, y) = ((i as i32 % side) as f32 + 0.5, (i as i32 / side) as f32 + 0.5);
        // Signed distance to the rounded square: negative inside.
        let (qx, qy) = ((x - half).abs() - (half - radius), (y - half).abs() - (half - radius));
        let edge = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - radius;
        let cover = (0.5 - edge).clamp(0.0, 1.0);
        // How much of this pixel belongs to one of the four white tiles.
        let tile = ((((*p >> 16) & 255) as f32 - 42.0) / 213.0).clamp(0.0, 1.0);
        // A lit rim and a soft shine from the top make it read as glass.
        let rim = (1.0 - (-edge - 0.5).max(0.0) / (1.6 * d)).clamp(0.0, 1.0);
        let shine = glass * (rim * 0.75 + (1.0 - y / side as f32).powi(2) * 0.3);
        let base = mix(1.0, 0.24, glass);
        let light = (tile + shine).min(1.0);
        let alpha = mix(base, 1.0, light);
        // Premultiplied: the tinted body plus white on top of it.
        let part = |dark: f32, clear: f32, shift: u32| {
            let value = mix(dark, clear, glass) * base * (1.0 - light) + 255.0 * light;
            ((value.min(alpha * 255.0) * cover) as u32) << shift
        };
        *p = (((alpha * cover * 255.0) as u32) << 24) | part(42.0, 225.0, 16) | part(36.0, 238.0, 8) | part(48.0, 255.0, 0);
    }
    if crate::update::available().is_some() { dot(canvas.px(), side, d); }
    let (size, origin) = (SIZE { cx: side, cy: side }, POINT { x: 0, y: 0 });
    let blend = BLENDFUNCTION { BlendOp: 0, BlendFlags: 0, SourceConstantAlpha: (235.0 * opacity) as u8, AlphaFormat: 1 };
    UpdateLayeredWindow(h, null_mut(), null(), &size, canvas.dc, &origin, 0, &blend, ULW_ALPHA);
}

/// A green dot with a white ring in the top-right corner: a new version is out.
fn dot(px: &mut [u32], side: i32, d: f32) {
    let (cx, cy, radius) = (side as f32 - 8.0 * d, 8.0 * d, 7.0 * d);
    for (i, p) in px.iter_mut().enumerate() {
        let (x, y) = ((i as i32 % side) as f32 + 0.5, (i as i32 / side) as f32 + 0.5);
        let away = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
        let cover = (radius + 0.5 - away).clamp(0.0, 1.0);
        if cover == 0.0 { continue; }
        let green = (radius - 1.5 * d + 0.5 - away).clamp(0.0, 1.0);
        let old = *p;
        let part = |shift: u32, inner: f32| {
            let colour = 255.0 + (inner - 255.0) * green;
            ((colour * cover + ((old >> shift) & 255) as f32 * (1.0 - cover)) as u32) << shift
        };
        let alpha = (255.0 * cover + (old >> 24) as f32 * (1.0 - cover)) as u32;
        *p = alpha << 24 | part(16, 46.0) | part(8, 204.0) | part(0, 113.0);
    }
}

/// Magnet: glide to the nearest edge of the monitor the button is on.
unsafe fn snap(h: HWND) {
    let mut r: RECT = mem::zeroed();
    GetWindowRect(h, &mut r);
    let mut m: MONITORINFO = mem::zeroed();
    m.cbSize = mem::size_of::<MONITORINFO>() as u32;
    GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut m);
    let (a, side, gap) = (m.rcWork, r.right - r.left, (12.0 * scale()) as i32);
    let (lx, hx, ly, hy) = (a.left + gap, a.right - side - gap, a.top + gap, a.bottom - side - gap);
    let (x, y) = (r.left.clamp(lx, hx), r.top.clamp(ly, hy));
    let options = [((x - lx).abs(), lx, y), ((hx - x).abs(), hx, y), ((y - ly).abs(), x, ly), ((hy - y).abs(), x, hy)];
    let (_, tx, ty) = *options.iter().min_by_key(|o| o.0).unwrap();
    let start = std::time::Instant::now();
    loop {
        let t = (start.elapsed().as_secs_f32() / 0.18).min(1.0);
        let e = 1.0 - (1.0 - t).powi(3);
        let l = |p: i32, q: i32| p + ((q - p) as f32 * e) as i32;
        SetWindowPos(h, HWND_TOPMOST, l(r.left, tx), l(r.top, ty), 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
        if t >= 1.0 { break; }
        DwmFlush();
    }
}

unsafe fn full_screen_app() -> bool {
    if windows_sys::Win32::System::SystemInformation::GetTickCount64() < 90_000 { return false; }
    let mut state = 0;
    // 3: exclusive Direct3D full screen, 4: presentation mode.
    if SHQueryUserNotificationState(&mut state) == 0 && (state == 3 || state == 4) { return true; }
    let f = GetForegroundWindow();
    if f.is_null() || f == GetShellWindow() { return false; }
    let mut class = [0u16; 32];
    let n = GetClassNameW(f, class.as_mut_ptr(), 32) as usize;
    let name = String::from_utf16_lossy(&class[..n]);
    if ["Progman", "WorkerW", "FrostShelf"].contains(&name.as_str()) { return false; }
    // Borderless games: no title bar and covering the whole monitor.
    if GetWindowLongW(f, GWL_STYLE) as u32 & WS_CAPTION == WS_CAPTION { return false; }
    let (mut r, mut m): (RECT, MONITORINFO) = (mem::zeroed(), mem::zeroed());
    m.cbSize = mem::size_of::<MONITORINFO>() as u32;
    GetWindowRect(f, &mut r);
    GetMonitorInfoW(MonitorFromWindow(f, MONITOR_DEFAULTTONEAREST), &mut m);
    let s = m.rcMonitor;
    r.left <= s.left && r.top <= s.top && r.right >= s.right && r.bottom >= s.bottom
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let mut c: POINT = mem::zeroed();
    GetCursorPos(&mut c);
    match msg {
        // Stay out of the way of full-screen games and videos.
        WM_TIMER => if IsWindowVisible(GetWindow(h, GW_OWNER)) == 0 && PRESS.get().is_none() {
            ShowWindow(h, if full_screen_app() { SW_HIDE } else { SW_SHOWNOACTIVATE });
        }
        // The taskbar may appear after the button at sign-in: move out of its way.
        WM_SETTINGCHANGE if wp == SPI_SETWORKAREA as usize && PRESS.get().is_none() => snap(h),
        WM_RBUTTONUP => {
            let version = concat!("FrostShelf ", env!("CARGO_PKG_VERSION"));
            let mut entries = vec![version, "-", "Live wallpaper", "Living scene…"];
            if crate::wallpaper::active() { entries.push("Stop wallpaper"); }
            entries.push(if crate::taskbar::enabled() { "Normal taskbar" } else { "Transparent taskbar" });
            entries.push(if crate::clock::enabled() { "Hide clock" } else { "Show clock" });
            entries.push("-");
            entries.push(if crate::startup::enabled() { "Don't start with Windows" } else { "Start with Windows" });
            entries.push(if crate::startup::fast() { "Normal sign-in" } else { "Faster sign-in" });
            entries.push(if crate::startup::instant() { "Normal start" } else { "Instant start" });
            entries.push(if crate::recording() { "Stop recording mode" } else { "Recording mode" });
            entries.extend(["Animation…", "-", "Settings", "Quit"]);
            let newer = crate::update::available().map(|v| format!("Update to {v}"));
            if crate::update::possible() {
                entries.insert(2, newer.as_deref().unwrap_or("Check for updates"));
                entries.insert(3, if crate::update::automatic() { "Stop automatic checks" } else { "Check automatically" });
                entries.insert(4, "-");
            }
            let choice = crate::menu::popup(h, &entries);
            match choice.checked_sub(1).and_then(|c| entries.get(c)).copied() {
                Some(label) if label.starts_with("Update to ") => crate::update::start(crate::update_installed),
                Some("Check for updates") => crate::update::check_now(crate::update_found),
                Some("Stop automatic checks" | "Check automatically") => crate::update::toggle_automatic(),
                Some("Show clock" | "Hide clock") => crate::clock::toggle(),
                Some("Recording mode" | "Stop recording mode") => crate::toggle_recording(),
                Some("Live wallpaper") => crate::wallpaper::choose(),
                Some("Living scene…") => {
                    let names = crate::pixel::names();
                    let mut list: Vec<&str> = names.iter().map(String::as_str).collect();
                    list.extend(["-", "Open scenes folder"]);
                    let choice = crate::menu::popup(h, &list);
                    match choice.checked_sub(1).and_then(|i| list.get(i)) {
                        Some(&"Open scenes folder") => { let _ = std::process::Command::new("explorer.exe").arg(crate::pixel::folder()).spawn(); }
                        Some(&name) => crate::wallpaper::start(format!("pixel:{name}")),
                        None => {}
                    }
                }
                Some("Stop wallpaper") => crate::wallpaper::stop(),
                Some("Transparent taskbar" | "Normal taskbar") => crate::taskbar::toggle(GetWindow(h, GW_OWNER)),
                Some("Start with Windows" | "Don't start with Windows") => crate::startup::toggle(),
                Some("Faster sign-in" | "Normal sign-in") => crate::startup::toggle_fast(),
                // Waits for the Windows permission prompt, so not on this thread.
                Some("Instant start" | "Normal start") => { std::thread::spawn(|| unsafe { crate::startup::toggle_instant() }); }
                Some("Animation…") => {
                    let grow = crate::grow_chosen();
                    let list = [if grow { "Glass" } else { "Glass  ✓" }, if grow { "Grow  ✓" } else { "Grow" }];
                    let choice = crate::menu::popup(h, &list);
                    if choice > 0 {
                        let path = config().with_file_name("animation.txt");
                        let _ = std::fs::create_dir_all(path.parent().unwrap());
                        let _ = std::fs::write(path, if choice == 2 { "grow" } else { "glass" });
                    }
                }
                Some("Settings") => { PostMessageW(GetWindow(h, GW_OWNER), crate::SETTINGS, 0, 0); }
                Some("Quit") => { PostMessageW(GetWindow(h, GW_OWNER), WM_CLOSE, 0, 0); }
                _ => {}
            }
        }
        WM_LBUTTONDOWN => {
            let mut r: RECT = mem::zeroed();
            GetWindowRect(h, &mut r);
            PRESS.set(Some((c.x, c.y, r.left, r.top, false)));
            SetCapture(h);
        }
        WM_MOUSEMOVE => if let Some((cx, cy, x, y, dragged)) = PRESS.get() {
            if dragged || (c.x - cx).abs() + (c.y - cy).abs() > 6 {
                PRESS.set(Some((cx, cy, x, y, true)));
                SetWindowPos(h, HWND_TOPMOST, x + c.x - cx, y + c.y - cy, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
        WM_LBUTTONUP => if let Some(press) = PRESS.take() {
            ReleaseCapture();
            if press.4 {
                snap(h);
                let mut r: RECT = mem::zeroed();
                GetWindowRect(h, &mut r);
                let path = config().with_file_name("button.txt");
                let _ = std::fs::create_dir_all(path.parent().unwrap());
                let _ = std::fs::write(path, format!("{} {}", r.left, r.top));
            } else {
                PostMessageW(GetWindow(h, GW_OWNER), TOGGLE, 0, 0);
            }
        }
        _ => return DefWindowProcW(h, msg, wp, lp),
    }
    0
}
