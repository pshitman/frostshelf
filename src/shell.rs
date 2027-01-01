//! Desktop enumeration and icon visibility. Never modifies any file.
use std::{collections::HashMap, sync::{Arc, Mutex}, time::SystemTime, mem, path::PathBuf, ptr::null_mut as null};
use windows_sys::core::GUID;
use windows_sys::Win32::{Foundation::{HWND, SIZE}, Graphics::Gdi::*, System::Com::CoTaskMemFree, UI::{Shell::*, WindowsAndMessaging::*}};

pub fn w(s: &str) -> Vec<u16> { s.encode_utf16().chain(Some(0)).collect() }

pub const PICTURES: &[&str] = &["png", "jpg", "jpeg", "jpe", "jfif", "gif", "bmp", "dib", "webp", "heic", "heif", "hif", "avif", "jxl", "jp2", "tif", "tiff", "ico", "cur", "svg", "psd", "tga", "qoi", "pbm", "pgm", "ppm", "pnm", "dds", "jxr", "wdp", "hdp", "dng", "cr2", "cr3", "nef", "nrw", "arw", "srf", "sr2", "orf", "rw2", "raf", "pef", "srw"];

pub const ICON: usize = 128;
/// `icon` holds ICON x ICON premultiplied ARGB pixels, or nothing while loading.
#[derive(Clone)]
pub struct Item { pub name: Vec<u16>, pub path: Vec<u16>, pub icon: Arc<Vec<u32>>, pub kind: usize, pub group: usize }

/// High-resolution shell icon through IShellItemImageFactory::GetImage.
pub unsafe fn image(path: &[u16]) -> Option<Vec<u32>> {
    let iid = GUID::from_u128(0xbcc18b79_ba16_442f_80c4_8a59c30c463b);
    let mut obj: *mut *const usize = std::ptr::null_mut();
    if SHCreateItemFromParsingName(path.as_ptr(), null(), &iid, &mut obj as *mut _ as _) != 0 { return None; }
    type Release = unsafe extern "system" fn(*mut *const usize) -> u32;
    type GetImage = unsafe extern "system" fn(*mut *const usize, SIZE, i32, *mut HBITMAP) -> i32;
    let release: Release = mem::transmute(*(*obj).add(2));
    let get: GetImage = mem::transmute(*(*obj).add(3));
    let mut bmp: HBITMAP = null();
    let hr = get(obj, SIZE { cx: ICON as i32, cy: ICON as i32 }, 4 /* icon only */, &mut bmp);
    release(obj);
    if hr != 0 { return None; }
    let mut bi: BITMAPINFO = mem::zeroed();
    bi.bmiHeader = BITMAPINFOHEADER { biSize: 40, biWidth: ICON as i32, biHeight: -(ICON as i32), biPlanes: 1, biBitCount: 32, ..mem::zeroed() };
    let mut px = vec![0u32; ICON * ICON];
    let dc = CreateCompatibleDC(null());
    let lines = GetDIBits(dc, bmp, 0, ICON as u32, px.as_mut_ptr() as _, &mut bi, DIB_RGB_COLORS);
    DeleteDC(dc);
    DeleteObject(bmp);
    if lines == 0 { return None; }
    if px.iter().all(|p| p >> 24 == 0) { px.iter_mut().for_each(|p| if *p != 0 { *p |= 0xff00_0000 }); }
    premultiply(&mut px);
    // Small icons can come back tiny inside a big canvas: enlarge those to fill it.
    let used: Vec<(usize, usize)> = (0..ICON * ICON).filter(|&i| px[i] >> 24 > 8).map(|i| (i % ICON, i / ICON)).collect();
    let (x0, x1) = (used.iter().map(|p| p.0).min()?, used.iter().map(|p| p.0).max()?);
    let (y0, y1) = (used.iter().map(|p| p.1).min()?, used.iter().map(|p| p.1).max()?);
    let side = (x1 - x0).max(y1 - y0) + 1;
    if side <= ICON / 2 {
        let (ox, oy) = ((x0 + x1 + 1).saturating_sub(side) / 2, (y0 + y1 + 1).saturating_sub(side) / 2);
        px = (0..ICON * ICON).map(|i| px[(oy + i / ICON * side / ICON).min(ICON - 1) * ICON + (ox + i % ICON * side / ICON).min(ICON - 1)]).collect();
    }
    Some(px)
}

/// Some icons come without premultiplied alpha, which shows as a pale halo around them.
fn premultiply(px: &mut [u32]) {
    let straight = px.iter().any(|&p| { let a = p >> 24; (p >> 16) & 255 > a || (p >> 8) & 255 > a || p & 255 > a });
    if !straight { return; }
    for p in px.iter_mut() {
        let (v, a) = (*p, *p >> 24);
        let c = |s: u32| (((v >> s) & 255) * a / 255) << s;
        *p = a << 24 | c(16) | c(8) | c(0);
    }
}

/// A large thumbnail for the hover preview: width, height, premultiplied ARGB.
pub unsafe fn thumbnail(path: &[u16], max: i32) -> Option<(i32, i32, Vec<u32>)> {
    let iid = GUID::from_u128(0xbcc18b79_ba16_442f_80c4_8a59c30c463b);
    let mut obj: *mut *const usize = std::ptr::null_mut();
    if SHCreateItemFromParsingName(path.as_ptr(), null(), &iid, &mut obj as *mut _ as _) != 0 { return None; }
    type Release = unsafe extern "system" fn(*mut *const usize) -> u32;
    type GetImage = unsafe extern "system" fn(*mut *const usize, SIZE, i32, *mut HBITMAP) -> i32;
    let release: Release = mem::transmute(*(*obj).add(2));
    let get: GetImage = mem::transmute(*(*obj).add(3));
    let mut bmp: HBITMAP = null();
    let hr = get(obj, SIZE { cx: max, cy: max }, 8 /* real thumbnails only, never the file icon */, &mut bmp);
    release(obj);
    if hr != 0 { return None; }
    let mut info: BITMAP = mem::zeroed();
    GetObjectW(bmp, mem::size_of::<BITMAP>() as i32, &mut info as *mut _ as _);
    let (w, h) = (info.bmWidth, info.bmHeight.abs());
    let mut px = Vec::new();
    if w > 0 && h > 0 && w <= 4096 && h <= 4096 {
        let mut bi: BITMAPINFO = mem::zeroed();
        bi.bmiHeader = BITMAPINFOHEADER { biSize: 40, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..mem::zeroed() };
        px = vec![0u32; (w * h) as usize];
        let dc = CreateCompatibleDC(null());
        if GetDIBits(dc, bmp, 0, h as u32, px.as_mut_ptr() as _, &mut bi, DIB_RGB_COLORS) == 0 { px.clear(); }
        DeleteDC(dc);
    }
    DeleteObject(bmp);
    if px.is_empty() { return None; }
    if px.iter().all(|p| p >> 24 == 0) { px.iter_mut().for_each(|p| *p |= 0xff00_0000); }
    premultiply(&mut px);
    Some((w, h, px))
}

type Cache = HashMap<Vec<u16>, (Option<SystemTime>, Vec<u16>, Arc<Vec<u32>>)>;
static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

fn folder(id: &windows_sys::core::GUID) -> Option<PathBuf> {
    unsafe {
        let mut p = null();
        let hr = SHGetKnownFolderPath(id, 0, null(), &mut p);
        let out = (hr == 0).then(|| {
            let len = (0..).take_while(|&i| *p.add(i) != 0).count();
            PathBuf::from(String::from_utf16_lossy(std::slice::from_raw_parts(p, len)))
        });
        CoTaskMemFree(p as _);
        out
    }
}

/// Sends names at once, then real icons in batches. Unchanged files come from the cache.
pub fn items(mut send: impl FnMut(Vec<Item>)) {
    let mut found = Vec::new();
    for dir in [&FOLDERID_Desktop, &FOLDERID_PublicDesktop].into_iter().filter_map(folder) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if e.file_name().eq_ignore_ascii_case("desktop.ini") { continue; }
            let path = e.path();
            let ext = path.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
            let kind = if ["lnk", "url", "exe"].contains(&ext.as_str()) { 0 } else if path.is_dir() { 1 }
                else if PICTURES.contains(&ext.as_str()) { 2 } else { 3 };
            let stem = if kind == 0 { path.file_stem() } else { path.file_name() };
            let name = stem.map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let time = e.metadata().and_then(|m| m.modified()).ok();
            if let Some(p) = path.to_str() { found.push((kind, name.to_lowercase(), w(p), w(&name), time)); }
        }
    }
    found.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    let mut guard = CACHE.lock().unwrap();
    let cache = guard.get_or_insert_with(HashMap::new);
    let cached = |c: &Cache, path: &Vec<u16>, t| c.get(path).filter(|v| v.0 == t).map(|v| (v.1.clone(), v.2.clone()));
    let missing = found.iter().filter(|f| cached(cache, &f.2, f.4).is_none()).count();
    let snapshot = |c: &Cache| found.iter().map(|f| {
        let (name, icon) = cached(c, &f.2, f.4).unwrap_or_else(|| (f.3.clone(), Arc::default()));
        Item { name, path: f.2.clone(), icon, kind: f.0, group: 0 }
    }).collect::<Vec<_>>();
    if missing > 0 { send(snapshot(cache)); }
    let mut done = 0;
    for f in &found {
        if cached(cache, &f.2, f.4).is_some() { continue; }
        unsafe {
            let mut i: SHFILEINFOW = mem::zeroed();
            let ok = SHGetFileInfoW(f.2.as_ptr(), 0, &mut i, mem::size_of_val(&i) as u32,
                SHGFI_DISPLAYNAME);
            if ok != 0 {
                let n = i.szDisplayName.iter().position(|&c| c == 0).unwrap_or(0);
                let mut name = i.szDisplayName[..n].to_vec();
                name.push(0);
                cache.insert(f.2.clone(), (f.4, name, Arc::new(image(&f.2).unwrap_or_default())));
            }
        }
        done += 1;
        if done % 8 == 0 { send(snapshot(cache)); }
    }
    send(snapshot(cache));
}

/// The user's and the public Desktop folders.
pub fn desktop_dirs() -> Vec<PathBuf> {
    [&FOLDERID_Desktop, &FOLDERID_PublicDesktop].into_iter().filter_map(folder).collect()
}

fn icon_view() -> HWND {
    unsafe {
        let (defview, list, worker) = (w("SHELLDLL_DefView"), w("SysListView32"), w("WorkerW"));
        let progman = FindWindowW(w("Progman").as_ptr(), null());
        let mut view = FindWindowExW(progman, null(), defview.as_ptr(), null());
        let mut top = null();
        while view.is_null() {
            top = FindWindowExW(null(), top, worker.as_ptr(), null());
            if top.is_null() { return null(); }
            view = FindWindowExW(top, null(), defview.as_ptr(), null());
        }
        FindWindowExW(view, null(), list.as_ptr(), null())
    }
}

/// False while Explorer is still starting.
pub fn icons_ready() -> bool { !icon_view().is_null() }
pub fn icons_visible() -> bool { unsafe { IsWindowVisible(icon_view()) != 0 } }
pub fn show_icons(show: bool) { unsafe { ShowWindow(icon_view(), if show { SW_SHOW } else { SW_HIDE }); } }
