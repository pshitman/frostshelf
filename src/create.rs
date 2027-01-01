//! "New…" on empty panel space: a folder or a file on the Desktop. Never overwrites.
use crate::{groups, menu, shell::{self, w}};
use std::{io::Write, mem, path::{Path, PathBuf}, ptr::null_mut};
use windows_sys::Win32::{Foundation::HWND, System::Registry::*};

/// The empty Office document that Explorer's own "New" menu copies, if Office is installed.
unsafe fn template(key: &str) -> Option<PathBuf> {
    let mut buffer = [0u16; 520];
    let mut bytes = mem::size_of_val(&buffer) as u32;
    if RegGetValueW(HKEY_CLASSES_ROOT, w(key).as_ptr(), w("FileName").as_ptr(), RRF_RT_REG_SZ, null_mut(), buffer.as_mut_ptr() as _, &mut bytes) != 0 { return None; }
    let name = PathBuf::from(String::from_utf16_lossy(&buffer[..(bytes as usize / 2).saturating_sub(1)]));
    let windows = PathBuf::from(std::env::var_os("SystemRoot")?);
    [name.clone(), windows.join("ShellNew").join(&name)].into_iter().find(|p| p.is_absolute() && p.is_file())
}

fn free_name(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let mut path = dir.join(format!("{stem}{ext}"));
    let mut n = 2;
    while path.exists() { path = dir.join(format!("{stem} ({n}){ext}")); n += 1; }
    path
}

pub unsafe fn show(h: HWND) {
    const EMPTY_ZIP: &[u8] = b"PK\x05\x06\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0";
    // label, default name, extension, contents, Office template
    let mut kinds: Vec<(&str, &str, &str, &[u8], Option<PathBuf>)> = vec![
        ("Folder", "New folder", "", b"", None),
        ("Text document", "New text document", ".txt", b"", None),
        ("Rich text document", "New document", ".rtf", b"{\\rtf1}", None),
        ("ZIP archive", "New archive", ".zip", EMPTY_ZIP, None),
    ];
    for (label, stem, ext, key) in [
        ("Word document", "New Word document", ".docx", ".docx\\Word.Document.12\\ShellNew"),
        ("Excel workbook", "New workbook", ".xlsx", ".xlsx\\Excel.Sheet.12\\ShellNew"),
        ("PowerPoint presentation", "New presentation", ".pptx", ".pptx\\PowerPoint.Show.12\\ShellNew"),
    ] {
        if let Some(t) = template(key) { kinds.push((label, stem, ext, b"", Some(t))); }
    }
    let labels: Vec<&str> = kinds.iter().map(|k| k.0).collect();
    let Some(kind) = menu::popup(h, &labels).checked_sub(1).and_then(|i| kinds.get(i)) else { return };
    let Some(name) = groups::ask_name(h, kind.0, kind.1) else { return };
    let name: String = name.chars().filter(|c| !"\\/:*?\"<>|".contains(*c)).collect();
    let name = name.trim().trim_end_matches('.');
    let Some(dir) = shell::desktop_dirs().into_iter().next() else { return };
    let path = free_name(&dir, if name.is_empty() { kind.1 } else { name }, kind.2);
    // The desktop watcher then adds it to the panel.
    let _ = if kind.0 == "Folder" { std::fs::create_dir(&path) }
        else if let Some(t) = &kind.4 { std::fs::copy(t, &path).map(|_| ()) }
        else { std::fs::OpenOptions::new().write(true).create_new(true).open(&path).and_then(|mut f| f.write_all(kind.3)) };
}
