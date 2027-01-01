//! Hover preview: a small glass card beside the items showing a picture, text or code.
//! Files are read on a worker thread and only the first part is loaded.
use crate::{images, panel_under, render::{render_glass, Canvas, Style}, scale, shell::{self, w}};
use std::{cell::RefCell, io::Read, mem, ptr::{null, null_mut}, sync::{atomic::{AtomicU32, Ordering::SeqCst}, Mutex}, time::Instant};
use windows_sys::Win32::{Foundation::*, Graphics::{Dwm::*, Gdi::*}, System::{Com::*, LibraryLoader::GetModuleHandleW},
    UI::WindowsAndMessaging::*};

const READY: u32 = WM_APP + 20;
const STEP: u32 = WM_APP + 21;
const SHOW: usize = 1;
const HIDE: usize = 2;
const LIMIT: u64 = 64 * 1024;
const PICTURE_LIMIT: u64 = 80 * 1024 * 1024;
const LINES: usize = 600;

pub enum Content {
    Picture { w: i32, h: i32, px: Vec<u32> },
    /// Lines of a source file or a text file.
    Text { lines: Vec<String>, lang: Lang },
}

#[derive(Clone, Copy, PartialEq)]
pub enum Lang { Plain, Markup, Code, Hash }

#[derive(Clone)]
pub struct Target { pub name: Vec<u16>, pub path: Vec<u16>, pub kind: usize, pub tile_x: i32, pub panel: RECT }

#[derive(Default)]
struct Preview {
    win: isize,
    wanted: Option<Target>,
    shown: Option<Target>,
    content: Option<Content>,
    canvas: Option<Canvas>,
    back: Vec<u32>,
    rect: (i32, i32, i32, i32), // x, y, width, height
    scroll: usize,
    anim: Option<(Instant, bool)>, // start, closing
}
thread_local!(static P: RefCell<Preview> = RefCell::default());
static TICKET: AtomicU32 = AtomicU32::new(0);
static LOADED: Mutex<Option<(u32, Option<Content>)>> = Mutex::new(None);

fn extension(path: &[u16]) -> String {
    let p = String::from_utf16_lossy(path);
    let p = p.trim_end_matches('\0');
    std::path::Path::new(p).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

fn language(ext: &str) -> Lang {
    match ext {
        "html" | "htm" | "xml" | "svg" | "vue" | "xaml" => Lang::Markup,
        "css" | "scss" | "less" | "js" | "mjs" | "cjs" | "ts" | "jsx" | "tsx" | "json" | "rs" | "c" | "cpp" | "h" | "hpp"
        | "cs" | "java" | "kt" | "go" | "php" | "swift" | "dart" | "sql" | "lua" => Lang::Code,
        "py" | "sh" | "ps1" | "yml" | "yaml" | "toml" | "rb" | "conf" => Lang::Hash,
        _ => Lang::Plain,
    }
}

/// Splits file bytes into lines, or None for a binary file.
fn decode(bytes: &[u8]) -> Option<Vec<String>> {
    let text = if bytes.starts_with(&[0xff, 0xfe]) {
        String::from_utf16_lossy(&bytes[2..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>())
    } else {
        if bytes.contains(&0) { return None; }
        String::from_utf8_lossy(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes)).into_owned()
    };
    Some(text.lines().take(LINES).map(|l| l.chars().take(240).collect::<String>().replace('\t', "    ")).collect())
}

// SVG has no Windows thumbnail by default, so it falls back to its source code.
fn is_picture(ext: &str) -> bool { shell::PICTURES.contains(&ext) }

/// Only these get a card at all; anything else (PDF, video, archives...) shows nothing.
fn viewable(path: &[u16]) -> bool {
    let ext = extension(path);
    is_picture(&ext) || language(&ext) != Lang::Plain || ["txt", "md", "log", "csv", "ini", "cfg"].contains(&ext.as_str())
}

/// None when there turns out to be nothing to show.
fn load(t: &Target) -> Option<Content> {
    let ext = extension(&t.path);
    if is_picture(&ext) {
        if let Some((w, h, px)) = unsafe { shell::thumbnail(&t.path, 900) } { return Some(Content::Picture { w, h, px }); }
    }
    let path = String::from_utf16_lossy(&t.path[..t.path.len().saturating_sub(1)]);
    // Online-only cloud files must not be downloaded just because the mouse passed over them.
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if std::fs::metadata(&path).is_ok_and(|m| m.file_attributes() & 0x0044_0000 != 0) { return None; }
    }
    // Pictures Windows cannot read itself are decoded here; those need the whole file.
    let picture = is_picture(&ext) && ext != "svg";
    let mut bytes = Vec::new();
    std::fs::File::open(&path).and_then(|f| f.take(if picture { PICTURE_LIMIT } else { LIMIT }).read_to_end(&mut bytes)).ok()?;
    if picture { return images::decode(&ext, &bytes).map(|(w, h, px)| Content::Picture { w, h, px }); }
    let lines = decode(&bytes).filter(|l| !l.is_empty())?;
    Some(Content::Text { lines, lang: language(&ext) })
}

// Text colours, written as 0x00BBGGRR.
const BASE: u32 = 0xf2ecec;
const COMMENT: u32 = 0x8fa88a;
const STRING: u32 = 0x7ec3f5;
const NUMBER: u32 = 0xa8e6c0;
const KEYWORD: u32 = 0xe89ad0;
const TAG: u32 = 0xf5bd7a;

const WORDS: &str = " as async await break case catch class const continue def default do elif else enum export extends false fn for from func function if impl import in interface let match mod mut new none null package private pub public return self static struct super switch this throw trait true try type undefined use var void while yield ";

/// Cuts a line into coloured pieces. `block` remembers an open comment between lines.
pub fn highlight(line: &str, lang: Lang, block: &mut Option<&'static str>) -> Vec<(String, u32)> {
    let c: Vec<char> = line.chars().collect();
    let starts = |i: usize, p: &str| p.chars().enumerate().all(|(k, ch)| c.get(i + k) == Some(&ch));
    let mut out: Vec<(String, u32)> = Vec::new();
    let mut push = |from: usize, to: usize, color: u32| {
        if to <= from { return; }
        let s: String = c[from..to].iter().collect();
        match out.last_mut() { Some(last) if last.1 == color => last.0 += &s, _ => out.push((s, color)) }
    };
    let mut i = 0;
    while i < c.len() {
        let from = i;
        if let Some(end) = *block {
            while i < c.len() && !starts(i, end) { i += 1; }
            if i < c.len() { i += end.len(); *block = None; }
            push(from, i, COMMENT);
        } else if starts(i, "/*") && lang != Lang::Hash {
            *block = Some("*/"); i += 2; push(from, i, COMMENT);
        } else if starts(i, "<!--") && lang == Lang::Markup {
            *block = Some("-->"); i += 4; push(from, i, COMMENT);
        } else if (lang == Lang::Hash && c[i] == '#') || (lang != Lang::Hash && starts(i, "//") && (i == 0 || c[i - 1] != ':')) {
            i = c.len(); push(from, i, COMMENT);
        } else if c[i] == '"' || c[i] == '`' || (c[i] == '\'' && c[i + 1..].contains(&'\'')) {
            let q = c[i]; i += 1;
            while i < c.len() && c[i] != q { i += if c[i] == '\\' { 2 } else { 1 }; }
            i = (i + 1).min(c.len()); push(from, i, STRING);
        } else if lang == Lang::Markup && c[i] == '<' {
            i += 1;
            while i < c.len() && (c[i].is_alphanumeric() || "/!-:".contains(c[i])) { i += 1; }
            push(from, i, TAG);
        } else if lang == Lang::Markup && c[i] == '>' {
            i += 1; push(from, i, TAG);
        } else if c[i].is_alphabetic() || c[i] == '_' {
            while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_' || c[i] == '-') { i += 1; }
            let word: String = c[from..i].iter().collect();
            push(from, i, if WORDS.contains(&format!(" {word} ")) { KEYWORD } else { BASE });
        } else if c[i].is_ascii_digit() {
            while i < c.len() && (c[i].is_ascii_alphanumeric() || c[i] == '.' || c[i] == '%') { i += 1; }
            push(from, i, NUMBER);
        } else {
            i += 1; push(from, i, BASE);
        }
    }
    out
}

fn right_to_left(line: &str) -> bool {
    line.chars().find(|c| c.is_alphabetic()).is_some_and(|c| ('\u{590}'..='\u{8ff}').contains(&c) || ('\u{fb1d}'..='\u{fefc}').contains(&c))
}

/// Draws the whole card: glass, file name, then the content.
pub unsafe fn draw(c: &Canvas, back: &[u32], name: &[u16], content: &Content, scroll: usize, d: f32) {
    let p = |v: f32| (v * d) as i32;
    if !c.copy_from(back) { c.round(RECT { left: 0, top: 0, right: c.w, bottom: c.h }, 0.0, 0x1c1a20, 1.0); }
    c.text(name, RECT { left: p(20.0), top: p(16.0), right: c.w - p(20.0), bottom: p(44.0) }, 16.0 * d, 600, 0xffffff, DT_LEFT);
    c.round(RECT { left: p(20.0), top: p(48.0), right: c.w - p(20.0), bottom: p(48.0) + 1 }, 0.0, 0x000000, 0.3);
    let body = RECT { left: p(16.0), top: p(60.0), right: c.w - p(16.0), bottom: c.h - p(18.0) };
    match content {
        Content::Picture { w: pw, h: ph, px } => c.picture(body, *pw, *ph, px, 14.0 * d),
        Content::Text { lines, lang } => {
            let line = p(19.0).max(1);
            let visible = ((body.bottom - body.top) / line).max(0) as usize;
            let scroll = scroll.min(lines.len().saturating_sub(visible));
            let advance = c.advance(13.0 * d);
            let mut block = None;
            for (n, text) in lines.iter().enumerate().take(scroll + visible) {
                // Lines above the view are still scanned, to know about open comments.
                let parts = if *lang == Lang::Plain { Vec::new() } else { highlight(text, *lang, &mut block) };
                if n < scroll { continue; }
                let top = body.top + (n - scroll) as i32 * line;
                let row = RECT { left: body.left + p(4.0), top, right: body.right, bottom: top + line };
                if text.trim().is_empty() { continue; }
                if *lang == Lang::Plain {
                    let s = w(text);
                    let heading = text.starts_with('#');
                    let align = if right_to_left(text) { DT_RIGHT | DT_RTLREADING } else { DT_LEFT };
                    c.text(&s, row, 13.0 * d, if heading { 700 } else { 400 }, if heading { TAG } else { BASE }, align);
                } else if !text.is_ascii() {
                    // Mixed scripts have uneven widths, so the line is drawn in one piece.
                    c.mono(&w(text), row, 13.0 * d, BASE);
                } else {
                    let mut x = row.left as f32;
                    for (part, color) in parts {
                        if x >= row.right as f32 { break; }
                        if !part.trim().is_empty() { c.mono(&w(&part), RECT { left: x as i32, ..row }, 13.0 * d, color); }
                        x += part.len() as f32 * advance;
                    }
                }
            }
        }
    }
}

unsafe fn redraw(win: HWND) {
    P.with_borrow(|s| {
        if let (Some(c), Some(t), Some(content)) = (&s.canvas, &s.shown, &s.content) { draw(c, &s.back, &t.name, content, s.scroll, scale()); }
    });
    InvalidateRect(win, null(), 0);
}

unsafe fn window(owner: HWND) -> HWND {
    let have = P.with_borrow(|s| s.win);
    if have != 0 { return have as HWND; }
    let (class, inst) = (w("FrostShelfPreview"), GetModuleHandleW(null()));
    let wc = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        lpszClassName: class.as_ptr(), ..mem::zeroed() };
    RegisterClassW(&wc);
    let h = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_NOACTIVATE, class.as_ptr(), null(), WS_POPUP,
        0, 0, 1, 1, owner, null_mut(), inst, null());
    SetWindowDisplayAffinity(h, crate::affinity());
    P.with_borrow_mut(|s| s.win = h as isize);
    h
}

unsafe fn cursor_inside(win: HWND) -> bool {
    let (mut c, mut r): (POINT, RECT) = (mem::zeroed(), mem::zeroed());
    GetCursorPos(&mut c);
    GetWindowRect(win, &mut r);
    IsWindowVisible(win) != 0 && c.x >= r.left && c.x < r.right && c.y >= r.top && c.y < r.bottom
}

/// Called whenever the hovered tile changes. Short delays stop flicker while the mouse travels.
pub unsafe fn hover(owner: HWND, target: Option<Target>) {
    let win = window(owner);
    KillTimer(win, SHOW);
    KillTimer(win, HIDE);
    TICKET.fetch_add(1, SeqCst); // anything still loading is out of date
    // Applications, shortcuts and files that cannot be shown get no card.
    match target.filter(|t| t.kind >= 2 && viewable(&t.path)) {
        Some(t) => {
            // A card that is already fading out has to be opened again.
            let same = P.with_borrow(|s| s.anim.is_none_or(|a| !a.1) && s.shown.as_ref().is_some_and(|x| x.path == t.path));
            if !same {
                P.with_borrow_mut(|s| s.wanted = Some(t));
                SetTimer(win, SHOW, 320, None);
            }
        }
        None => { SetTimer(win, HIDE, 250, None); }
    }
}

/// Removes the card at once.
pub unsafe fn close() {
    let win = P.with_borrow(|s| s.win) as HWND;
    if win.is_null() { return; }
    KillTimer(win, SHOW);
    KillTimer(win, HIDE);
    TICKET.fetch_add(1, SeqCst);
    ShowWindow(win, SW_HIDE);
    P.with_borrow_mut(|s| *s = Preview { win: s.win, ..Default::default() });
}

/// Scrolls the text if the mouse is over the card. Returns true when it used the wheel.
pub unsafe fn wheel(wp: WPARAM) -> bool {
    let win = P.with_borrow(|s| s.win) as HWND;
    if win.is_null() || !cursor_inside(win) { return false; }
    let up = (wp >> 16) as i16 > 0;
    P.with_borrow_mut(|s| {
        let Some(Content::Text { lines, .. }) = &s.content else { return };
        let visible = ((s.rect.3 as f32 / scale() - 78.0) / 19.0).max(1.0) as usize;
        let max = lines.len().saturating_sub(visible);
        s.scroll = if up { s.scroll.saturating_sub(3) } else { (s.scroll + 3).min(max) };
    });
    redraw(win);
    true
}

unsafe fn start_load(win: HWND) {
    let Some(t) = P.with_borrow(|s| s.wanted.clone()) else { return };
    if cursor_inside(win) { return; }
    let ticket = TICKET.fetch_add(1, SeqCst) + 1;
    let win = win as isize;
    std::thread::spawn(move || unsafe {
        CoInitializeEx(null(), COINIT_APARTMENTTHREADED as _);
        let content = load(&t);
        CoUninitialize();
        if TICKET.load(SeqCst) == ticket {
            *LOADED.lock().unwrap() = Some((ticket, content));
            PostMessageW(win as HWND, READY, 0, 0);
        }
    });
}

/// Places the card on the side away from the hovered tile, then animates it in.
unsafe fn present(win: HWND) {
    let Some((ticket, content)) = LOADED.lock().unwrap().take() else { return };
    if ticket != TICKET.load(SeqCst) { return; }
    let Some(t) = P.with_borrow_mut(|s| s.wanted.take()) else { return };
    let Some(content) = content else { return dismiss(win) };
    let d = scale();
    let p = |v: f32| (v * d) as i32;
    let r = t.panel;
    let width = p(460.0).min((r.right - r.left) * 2 / 5);
    let height = r.bottom - r.top - p(76.0);
    let right = t.tile_x < (r.left + r.right) / 2;
    let x = if right { r.right - width - p(14.0) } else { r.left + p(14.0) };
    let y = r.top + p(62.0);
    let style = Style { radius: 26.0 * d, bevel: 24.0 * d, luma: 52.0, pill: None };
    let back = panel_under(x, y, width, height).map(|src| render_glass(&src, width as usize, height as usize, d, &style)).unwrap_or_default();
    // Already open on the same side: swap the content without moving.
    let stay = IsWindowVisible(win) != 0 && P.with_borrow(|s| s.rect.0 == x && s.anim.is_none_or(|a| !a.1));
    P.with_borrow_mut(|s| {
        s.rect = (x, y, width, height);
        s.shown = Some(t);
        s.content = Some(content);
        s.canvas = Some(Canvas::new(width, height));
        s.back = back;
        s.scroll = 0;
        s.anim = (!stay).then(|| (Instant::now(), false));
    });
    redraw(win);
    if !stay {
        let round = p(52.0);
        SetWindowRgn(win, CreateRoundRectRgn(0, 0, width + 1, height + 1, round, round), 0);
        SetLayeredWindowAttributes(win, 0, 0, LWA_ALPHA);
        SetWindowPos(win, HWND_TOPMOST, x, y, width, height, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        PostMessageW(win, STEP, 0, 0);
    }
    UpdateWindow(win);
}

/// Slides and fades; opening overshoots very slightly, like something springy.
unsafe fn step(win: HWND) {
    let Some(((start, closing), (x, y, width, height), panel)) = P.with_borrow(|s| Some((s.anim?, s.rect, s.shown.as_ref()?.panel))) else { return };
    let t = (start.elapsed().as_secs_f32() / if closing { 0.13 } else { 0.30 }).min(1.0);
    let side = if x + width / 2 > (panel.left + panel.right) / 2 { 1.0 } else { -1.0 };
    let u = t - 1.0;
    let ease = if closing { 1.0 - t * t } else { 1.0 + 2.2 * u * u * u + 1.2 * u * u };
    let shift = ((1.0 - ease) * 54.0 * scale() * side) as i32;
    let alpha = if closing { 1.0 - t } else { (t * 2.2).min(1.0) };
    SetWindowPos(win, HWND_TOPMOST, x + shift, y, width, height, SWP_NOACTIVATE);
    SetLayeredWindowAttributes(win, 0, (alpha * 255.0) as u8, LWA_ALPHA);
    DwmFlush();
    if t < 1.0 { PostMessageW(win, STEP, 0, 0); return; }
    if closing { close(); } else { P.with_borrow_mut(|s| s.anim = None); }
}

/// Fades the card away.
unsafe fn dismiss(win: HWND) {
    let start = P.with_borrow_mut(|s| {
        let go = s.shown.is_some() && s.anim.is_none_or(|a| !a.1);
        if go { s.anim = Some((Instant::now(), true)); }
        go
    });
    if start { PostMessageW(win, STEP, 0, 0); }
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = mem::zeroed();
            let dc = BeginPaint(h, &mut ps);
            P.with_borrow(|s| if let Some(c) = &s.canvas { BitBlt(dc, 0, 0, c.w, c.h, c.dc, 0, 0, SRCCOPY); });
            EndPaint(h, &ps);
        }
        WM_ERASEBKGND => return 1,
        // Clicking the card must not take focus, or the panel would close.
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_MOUSEWHEEL => { wheel(wp); }
        WM_TIMER if wp == SHOW => { KillTimer(h, SHOW); start_load(h); }
        WM_TIMER if wp == HIDE => {
            // Stays while the mouse is on the card itself; checked again shortly.
            if !cursor_inside(h) {
                KillTimer(h, HIDE);
                dismiss(h);
            }
        }
        READY => present(h),
        STEP => step(h),
        _ => return DefWindowProcW(h, msg, wp, lp),
    }
    0
}
