//! Updates from the project's GitHub Releases. Nothing is installed unless the
//! person clicks. Downloads use the curl.exe that ships with Windows.
use crate::{config, shell::w};
use std::{os::windows::process::CommandExt, path::Path, process::Command, ptr::{null, null_mut}, sync::{atomic::{AtomicBool, Ordering::SeqCst}, Mutex}, time::Duration};
use windows_sys::Win32::{Foundation::*, Security::Cryptography::*, System::Threading::*, UI::WindowsAndMessaging::*};

const FILES: [&str; 2] = ["frostshelf.exe", "frostshelf_tap.dll"];
static NEWER: Mutex<Option<String>> = Mutex::new(None);
static WORKING: AtomicBool = AtomicBool::new(false);

/// "owner/name": set by GitHub Actions while building, otherwise from Cargo.toml.
fn repo() -> &'static str {
    option_env!("GITHUB_REPOSITORY").unwrap_or_else(|| env!("CARGO_PKG_REPOSITORY"))
        .trim_start_matches("https://github.com/").trim_end_matches('/')
}
pub fn possible() -> bool { !repo().is_empty() }
pub fn available() -> Option<String> { NEWER.lock().unwrap().clone() }

pub fn automatic() -> bool { !std::fs::read_to_string(config().with_file_name("updates.txt")).is_ok_and(|t| t == "0") }
pub fn toggle_automatic() {
    let path = config().with_file_name("updates.txt");
    let _ = std::fs::create_dir_all(path.parent().unwrap());
    let _ = std::fs::write(path, if automatic() { "0" } else { "1" });
}

fn curl(args: &[&str]) -> Option<String> {
    let program = Path::new(&std::env::var_os("SystemRoot")?).join("System32").join("curl.exe");
    let out = Command::new(program).args(["--silent", "--fail", "--proto", "=https", "--proto-redir", "=https", "--max-time", "120"])
        .args(args).creation_flags(CREATE_NO_WINDOW).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn number(version: &str) -> Option<(u32, u32, u32)> {
    let mut part = version.trim_start_matches('v').split('.').map(|p| p.parse().ok());
    Some((part.next()??, part.next()??, part.next()??))
}

/// The tag of the latest release, read from where /releases/latest redirects to.
/// This does not use the GitHub API, so its hourly limit does not apply.
fn latest() -> Option<String> {
    let url = format!("https://github.com/{}/releases/latest", repo());
    let target = curl(&["--output", "NUL", "--write-out", "%{redirect_url}", &url])?;
    let tag = target.rsplit_once("/releases/tag/")?.1.trim().to_string();
    number(&tag).map(|_| tag)
}

/// Looks once. `found` runs if there is a newer version. False if GitHub could not be read.
fn check(found: fn()) -> bool {
    let Some(tag) = latest() else { return false };
    if number(&tag) > number(env!("CARGO_PKG_VERSION")) {
        *NEWER.lock().unwrap() = Some(tag.trim_start_matches('v').to_string());
        found();
    }
    true
}

unsafe fn message(text: &str) {
    MessageBoxW(null_mut(), w(text).as_ptr(), w("FrostShelf").as_ptr(), MB_OK | MB_ICONINFORMATION | MB_TOPMOST);
}

/// Checks shortly after start, then every six hours.
pub fn watch(found: fn()) {
    if !possible() { return; }
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(30));
        loop {
            let read = !automatic() || check(found);
            // No network yet after sign-in: try again sooner.
            std::thread::sleep(Duration::from_secs(if read { 6 * 3600 } else { 600 }));
        }
    });
}

pub fn check_now(found: fn()) {
    std::thread::spawn(move || unsafe {
        if !check(found) { message("Could not read a release from GitHub. Try again later."); }
        else if available().is_none() { message("You have the latest version."); }
    });
}

unsafe fn sha256(data: &[u8]) -> Option<String> {
    let mut hash = [0u8; 32];
    let status = BCryptHash(BCRYPT_SHA256_ALG_HANDLE, null(), 0, data.as_ptr(), data.len() as u32, hash.as_mut_ptr(), 32);
    (status == 0).then(|| hash.iter().map(|b| format!("{b:02x}")).collect())
}

/// Downloads both files, checks them, then swaps them in. Windows lets a running
/// program be renamed, so the old files step aside and are deleted on next start.
unsafe fn install(version: &str) -> Result<(), &'static str> {
    let exe = std::env::current_exe().map_err(|_| "Could not find the program.")?;
    let folder = exe.parent().ok_or("Could not find the program.")?;
    let base = format!("https://github.com/{}/releases/download/v{version}", repo());
    let sums = curl(&["--location", &format!("{base}/SHA256SUMS")]).ok_or("The download failed.")?;
    let targets = [exe.clone(), folder.join(FILES[1])];
    let added = |path: &Path, end: &str| { let mut p = path.as_os_str().to_owned(); p.push(end); std::path::PathBuf::from(p) };
    for (name, target) in FILES.iter().zip(&targets) {
        let new = added(target, ".new");
        let to = new.to_str().ok_or("The folder name cannot be used.")?;
        curl(&["--location", "--output", to, &format!("{base}/{name}")]).ok_or("The download failed. Is the folder writable?")?;
        let expected = sums.lines().find_map(|l| { let (hash, file) = l.split_once(' ')?; (file.trim() == *name).then(|| hash.to_lowercase()) });
        let actual = std::fs::read(&new).ok().and_then(|data| sha256(&data));
        if expected.is_none() || expected != actual {
            let _ = std::fs::remove_file(&new);
            return Err("The downloaded file is damaged, so nothing was changed.");
        }
    }
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|t| t.as_secs()).unwrap_or(0);
    let mut moved = Vec::new();
    for target in &targets {
        let old = added(target, &format!(".{stamp}.old"));
        let had = target.exists();
        let ok = (!had || std::fs::rename(target, &old).is_ok()) && {
            if had { moved.push((target.clone(), old.clone())); }
            std::fs::rename(added(target, ".new"), target).is_ok()
        };
        if !ok {
            // Put everything back so the two files stay the same version.
            for (target, old) in moved { let _ = std::fs::remove_file(&target); let _ = std::fs::rename(old, target); }
            return Err("The files could not be replaced, so nothing was changed.");
        }
    }
    Ok(())
}

/// `restart` runs once the new files are in place.
pub fn start(restart: fn()) {
    let Some(version) = available() else { return };
    if WORKING.swap(true, SeqCst) { return; }
    std::thread::spawn(move || unsafe {
        match install(&version) {
            Ok(()) => restart(),
            Err(why) => { message(why); WORKING.store(false, SeqCst); }
        }
    });
}

/// In the new copy: waits for the old one to close, then removes the old files.
pub unsafe fn after(old_process: u32) {
    let p = OpenProcess(PROCESS_SYNCHRONIZE, 0, old_process);
    if !p.is_null() { WaitForSingleObject(p, 30_000); CloseHandle(p); }
    // The old watchdog puts the desktop icons back; let it finish first.
    std::thread::sleep(Duration::from_millis(1000));
}

/// A DLL still loaded in Explorer cannot be deleted yet; a later start gets it.
pub fn clean() {
    let Some(folder) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) else { return };
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if name.starts_with("frostshelf") && name.ends_with(".old") { let _ = std::fs::remove_file(entry.path()); }
    }
}
