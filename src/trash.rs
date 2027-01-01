//! The Recycle Bin, read straight from the $Recycle.Bin folders: each deleted
//! item is a `$R…` file plus a `$I…` record holding where it came from.
use crate::shell::{self, w, Item};
use std::{path::{Path, PathBuf}, sync::Arc};
use windows_sys::Win32::{Storage::FileSystem::GetLogicalDrives, UI::Shell::*};

fn info_of(data: &Path) -> Option<PathBuf> {
    Some(data.with_file_name(data.file_name()?.to_str()?.replacen("$R", "$I", 1)))
}

/// The original path and deletion time stored in a `$I` record.
fn record(info: &Path) -> Option<(PathBuf, u64)> {
    let b = std::fs::read(info).ok()?;
    let number = |at: usize| b.get(at..at + 8).map(|s| u64::from_le_bytes(s.try_into().unwrap()));
    let start = match number(0)? { 1 => 24, 2 => 28, _ => return None };
    let text: Vec<u16> = b.get(start..)?.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&c| c != 0).collect();
    Some((PathBuf::from(String::from_utf16_lossy(&text)), number(16)?))
}

/// Newest first. Sends the names at once, then again with their icons.
pub fn items(mut send: impl FnMut(Vec<Item>)) {
    let mut found = Vec::new();
    let drives = unsafe { GetLogicalDrives() };
    for letter in (0..26).filter(|i| drives & (1 << i) != 0).map(|i| (b'A' + i) as char) {
        // Folders of other users refuse to be listed, which is what we want.
        for user in std::fs::read_dir(format!("{letter}:\\$Recycle.Bin")).into_iter().flatten().flatten() {
            for e in std::fs::read_dir(user.path()).into_iter().flatten().flatten() {
                if !e.file_name().to_string_lossy().starts_with("$R") { continue; }
                let data = e.path();
                let Some((original, time)) = info_of(&data).and_then(|i| record(&i)) else { continue };
                let ext = original.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
                let kind = if ["lnk", "url", "exe"].contains(&ext.as_str()) { 0 } else if data.is_dir() { 1 }
                    else if ["png", "jpg", "jpeg", "gif", "bmp", "webp", "heic", "tif", "tiff", "svg"].contains(&ext.as_str()) { 2 } else { 3 };
                let name = original.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                if let Some(p) = data.to_str() { found.push((kind, time, Item { name: w(&name), path: w(p), icon: Arc::default(), kind, group: 0 })); }
            }
        }
    }
    found.sort_by_key(|f| (f.0, u64::MAX - f.1));
    let mut list: Vec<Item> = found.into_iter().map(|f| f.2).collect();
    send(list.clone());
    if list.is_empty() { return; }
    for item in list.iter_mut().take(300) {
        if let Some(icon) = unsafe { shell::image(&item.path) } { item.icon = Arc::new(icon); }
    }
    send(list);
}

/// Puts an item back where it was; never overwrites something already there.
pub fn restore(path: &[u16]) -> bool {
    let data = PathBuf::from(String::from_utf16_lossy(&path[..path.len() - 1]));
    let Some(info) = info_of(&data) else { return false };
    let Some((mut to, _)) = record(&info) else { return false };
    let mut n = 1;
    while to.exists() {
        let stem = to.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let ext = to.extension().map(|s| format!(".{}", s.to_string_lossy())).unwrap_or_default();
        to.set_file_name(format!("{stem} (restored{}){ext}", if n > 1 { format!(" {n}") } else { String::new() }));
        n += 1;
    }
    if let Some(dir) = to.parent() { let _ = std::fs::create_dir_all(dir); }
    let ok = std::fs::rename(&data, &to).is_ok();
    if ok {
        let _ = std::fs::remove_file(info);
        unsafe { SHChangeNotify(SHCNE_UPDATEDIR as _, SHCNF_PATHW, w(&to.parent().unwrap_or(&to).to_string_lossy()).as_ptr() as _, std::ptr::null()); }
    }
    ok
}

/// Permanent delete, after the caller has asked.
pub fn purge(path: &[u16]) {
    let data = PathBuf::from(String::from_utf16_lossy(&path[..path.len() - 1]));
    let gone = if data.is_dir() { std::fs::remove_dir_all(&data) } else { std::fs::remove_file(&data) };
    if gone.is_ok() { if let Some(info) = info_of(&data) { let _ = std::fs::remove_file(info); } }
}
