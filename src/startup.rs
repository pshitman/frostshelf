//! Start with Windows (current user only, no administrator rights needed).
use crate::{config, shell::w};
use std::{mem, ptr::null_mut};
use windows_sys::Win32::{Foundation::CloseHandle, System::{Registry::*, Threading::*},
    UI::{Shell::*, WindowsAndMessaging::SW_HIDE}};

const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const DELAY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Serialize";

fn flag(file: &str) -> Option<String> { std::fs::read_to_string(config().with_file_name(file)).ok() }
fn set_flag(file: &str, value: &str) {
    let path = config().with_file_name(file);
    if let Some(dir) = path.parent() { let _ = std::fs::create_dir_all(dir); }
    let _ = std::fs::write(path, value);
}

pub fn enabled() -> bool { flag("startup.txt").as_deref() != Some("0") }

/// On by default. Rewritten on every start, so moving the program keeps it working.
pub unsafe fn apply() {
    // With "Instant start" the scheduled task launches the program instead.
    if !enabled() || instant() { RegDeleteKeyValueW(HKEY_CURRENT_USER, w(RUN).as_ptr(), w("FrostShelf").as_ptr()); return; }
    let Ok(exe) = std::env::current_exe() else { return };
    let command = w(&format!("\"{}\" --startup", exe.display()));
    RegSetKeyValueW(HKEY_CURRENT_USER, w(RUN).as_ptr(), w("FrostShelf").as_ptr(), REG_SZ, command.as_ptr() as _, command.len() as u32 * 2);
}
pub unsafe fn toggle() {
    if enabled() && flag("task.txt").is_some_and(|t| !t.is_empty()) {
        // The task has to go too; keep everything as it is if that is refused.
        if !scheduler("/delete /tn FrostShelf /f") { return; }
        set_flag("task.txt", "");
    }
    set_flag("startup.txt", if enabled() { "0" } else { "1" });
    apply();
}

fn current() -> String { std::env::current_exe().map(|e| e.display().to_string()).unwrap_or_default() }

/// True when the scheduled task exists for this copy of the program.
pub fn instant() -> bool { flag("task.txt").is_some_and(|t| !t.is_empty() && t == current()) }

/// Runs schtasks with administrator rights (Windows asks once). True on success.
unsafe fn scheduler(arguments: &str) -> bool {
    let (verb, file, arguments) = (w("runas"), w("schtasks.exe"), w(arguments));
    let mut i: SHELLEXECUTEINFOW = mem::zeroed();
    i.cbSize = mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    i.fMask = SEE_MASK_NOCLOSEPROCESS;
    i.lpVerb = verb.as_ptr();
    i.lpFile = file.as_ptr();
    i.lpParameters = arguments.as_ptr();
    i.nShow = SW_HIDE as i32;
    if ShellExecuteExW(&mut i) == 0 || i.hProcess.is_null() { return false; }
    WaitForSingleObject(i.hProcess, 30_000);
    let mut code = 1;
    GetExitCodeProcess(i.hProcess, &mut code);
    CloseHandle(i.hProcess);
    code == 0
}

/// A logon task starts right at sign-in, ahead of the other startup programs,
/// with normal priority and without administrator rights for the program itself.
fn task_xml(user: &str, exe: &str) -> String {
    let safe = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let (user, exe) = (safe(user), safe(exe));
    format!(r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Triggers><LogonTrigger><Enabled>true</Enabled><UserId>{user}</UserId></LogonTrigger></Triggers>
  <Principals><Principal id="Author"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Author"><Exec><Command>{exe}</Command><Arguments>--startup</Arguments></Exec></Actions>
</Task>"#)
}

pub unsafe fn toggle_instant() {
    if instant() {
        if scheduler("/delete /tn FrostShelf /f") { set_flag("task.txt", ""); apply(); }
        return;
    }
    let var = |n: &str| std::env::var(n).unwrap_or_default();
    let user = format!("{}\\{}", var("USERDOMAIN"), var("USERNAME"));
    let exe = current();
    set_flag("startup.txt", "1"); // also makes sure the folder exists
    let file = config().with_file_name("task.xml");
    let bytes: Vec<u8> = std::iter::once(0xfeffu16).chain(task_xml(&user, &exe).encode_utf16()).flat_map(u16::to_le_bytes).collect();
    if std::fs::write(&file, bytes).is_err() { return; }
    if scheduler(&format!("/create /tn FrostShelf /xml \"{}\" /f", file.display())) { set_flag("task.txt", &exe); }
    apply();
}

/// Windows waits a few seconds before starting sign-in programs. This removes the wait.
/// It affects all of the user's startup programs, so it is a separate choice.
pub unsafe fn fast() -> bool {
    let (mut value, mut bytes) = (1u32, mem::size_of::<u32>() as u32);
    RegGetValueW(HKEY_CURRENT_USER, w(DELAY).as_ptr(), w("StartupDelayInMSec").as_ptr(), RRF_RT_REG_DWORD,
        null_mut(), &mut value as *mut u32 as _, &mut bytes) == 0 && value == 0
}
pub unsafe fn toggle_fast() {
    if fast() {
        RegDeleteKeyValueW(HKEY_CURRENT_USER, w(DELAY).as_ptr(), w("StartupDelayInMSec").as_ptr());
    } else {
        let zero = 0u32;
        RegSetKeyValueW(HKEY_CURRENT_USER, w(DELAY).as_ptr(), w("StartupDelayInMSec").as_ptr(), REG_DWORD, &zero as *const u32 as _, 4);
    }
}
