//! "Start with Windows" — three modes, cycled from the tray menu:
//!
//! * **Off** — nothing registered.
//! * **On** — a value in the current user's Run key
//!   (HKCU\Software\Microsoft\Windows\CurrentVersion\Run). Starts with
//!   normal rights; per-user, no admin needed.
//! * **On (Administrator)** — a Task Scheduler task with RunLevel
//!   HighestAvailable, so thaikeyfix starts *elevated* at sign-in with no
//!   UAC prompt. Needed for the hotkeys to reach apps that themselves run
//!   as administrator (hospital software like HOSxP, etc.), because Windows
//!   blocks simulated input from lower- to higher-privilege processes.
//!   Creating/removing the task requires elevation, so main.rs relaunches
//!   this same exe with `--install-admin-task` / `--remove-admin-task`
//!   through UAC (one prompt at toggle time only).

use std::os::windows::process::CommandExt;
use std::path::Path;

use winreg::{enums::HKEY_CURRENT_USER, RegKey};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "thaikeyfix";

/// Name of the elevated Task Scheduler task.
pub const ADMIN_TASK: &str = "thaikeyfix (admin)";

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StartupMode {
    Off,
    On,
    OnAdmin,
}

/// What is currently registered? (Admin task wins if both somehow exist.)
pub fn mode() -> StartupMode {
    if admin_task_exists() {
        StartupMode::OnAdmin
    } else if autostart_enabled() {
        StartupMode::On
    } else {
        StartupMode::Off
    }
}

/// Is the plain (non-admin) Run-key autostart registered?
pub fn autostart_enabled() -> bool {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(RUN_KEY)
        .and_then(|k| k.get_value::<String, _>(RUN_VALUE))
        .is_ok()
}

/// Register (or refresh) plain autostart pointing at THIS exe.
pub fn enable_autostart() -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN_KEY)?;
    key.set_value(RUN_VALUE, &format!("\"{}\"", exe.display()))
}

/// Remove the plain autostart entry.
pub fn disable_autostart() -> std::io::Result<()> {
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN_KEY)?;
    key.delete_value(RUN_VALUE)
}

/// Run schtasks.exe silently (no console window flash) and report success.
fn schtasks(args: &[&str]) -> bool {
    std::process::Command::new("schtasks")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output() // capture (and discard) output instead of inheriting a console
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Does the elevated task exist? (Querying needs no admin rights.)
pub fn admin_task_exists() -> bool {
    schtasks(&["/Query", "/TN", ADMIN_TASK])
}

/// Create (or replace) the elevated logon task pointing at THIS exe.
/// MUST already be running elevated — main.rs gets here via `runas`.
///
/// Built from XML rather than plain schtasks flags because only XML can set
/// ExecutionTimeLimit=PT0S — the schtasks default silently KILLS the task's
/// process after 72 hours, which for a resident tray app means thaikeyfix
/// would vanish three days after every reboot.
pub fn install_admin_task() -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let xml = task_xml(&exe);

    // Task Scheduler expects UTF-16LE with a BOM when the header says UTF-16.
    let mut bytes: Vec<u8> = vec![0xFF, 0xFE];
    for unit in xml.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    let xml_path = std::env::temp_dir().join("thaikeyfix_task.xml");
    std::fs::write(&xml_path, bytes)?;

    let ok = schtasks(&[
        "/Create",
        "/TN",
        ADMIN_TASK,
        "/XML",
        &xml_path.to_string_lossy(),
        "/F",
    ]);
    let _ = std::fs::remove_file(&xml_path);

    // Don't let the plain Run-key entry double-start a non-admin instance.
    let _ = disable_autostart();

    if ok {
        Ok(())
    } else {
        Err(std::io::Error::other("schtasks /Create failed"))
    }
}

/// Delete the elevated task. MUST already be running elevated.
pub fn remove_admin_task() -> std::io::Result<()> {
    if schtasks(&["/Delete", "/TN", ADMIN_TASK, "/F"]) {
        Ok(())
    } else {
        Err(std::io::Error::other("schtasks /Delete failed"))
    }
}

/// Task Scheduler definition: run this exe, elevated, at the current user's
/// logon, with no execution time limit.
fn task_xml(exe: &Path) -> String {
    let command = xml_escape(&format!("\"{}\"", exe.display()));
    let user = xml_escape(&format!(
        "{}\\{}",
        std::env::var("USERDOMAIN").unwrap_or_default(),
        std::env::var("USERNAME").unwrap_or_default()
    ));
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Start thaikeyfix elevated at sign-in (so its hotkeys also work in apps that run as administrator).</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{user}</UserId>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <StartWhenAvailable>true</StartWhenAvailable>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{command}</Command>
    </Exec>
  </Actions>
</Task>
"#
    )
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
