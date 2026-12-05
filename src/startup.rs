//! "Start with Windows" — a value in the current user's Run key
//! (HKCU\Software\Microsoft\Windows\CurrentVersion\Run). Starts with normal
//! rights; per-user, no admin needed.
//!
//! Fork note (purePutthipong): upstream's "On (Administrator)" mode was
//! removed. It registered a Task Scheduler task that runs this exe elevated
//! at every sign-in, while the exe usually lives in a user-writable folder —
//! any program running as the user could overwrite the exe and get silent
//! admin rights at the next sign-in. The task XML was also staged in %TEMP%,
//! where it could be swapped before the elevated schtasks call read it.

use winreg::{enums::HKEY_CURRENT_USER, RegKey};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "thaikeyfix";

/// Is autostart registered?
pub fn autostart_enabled() -> bool {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(RUN_KEY)
        .and_then(|k| k.get_value::<String, _>(RUN_VALUE))
        .is_ok()
}

/// Register (or refresh) autostart pointing at THIS exe.
pub fn enable_autostart() -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN_KEY)?;
    key.set_value(RUN_VALUE, &format!("\"{}\"", exe.display()))
}

/// Remove the autostart entry.
pub fn disable_autostart() -> std::io::Result<()> {
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN_KEY)?;
    key.delete_value(RUN_VALUE)
}
