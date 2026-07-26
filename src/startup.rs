//! "Start with Windows" — registers thaikeyfix in the current user's Run key
//! (HKCU\Software\Microsoft\Windows\CurrentVersion\Run) so it launches
//! automatically at sign-in. Per-user, no admin rights, and removing the
//! value fully undoes it. Toggled from the tray menu.

use winreg::{enums::HKEY_CURRENT_USER, RegKey};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "thaikeyfix";

/// Is autostart currently registered?
pub fn autostart_enabled() -> bool {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(RUN_KEY)
        .and_then(|k| k.get_value::<String, _>(RUN_VALUE))
        .is_ok()
}

/// Register (or refresh) autostart pointing at THIS exe. Also called on every
/// normal start while enabled, so if the exe is moved or updated through a
/// different path (winget, manual copy), the entry follows it.
pub fn enable_autostart() -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN_KEY)?;
    key.set_value(RUN_VALUE, &format!("\"{}\"", exe.display()))
}

/// Remove the autostart entry.
pub fn disable_autostart() -> std::io::Result<()> {
    // create_subkey opens the key with write access (the Run key always
    // exists on Windows); delete_value then removes just our entry.
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN_KEY)?;
    key.delete_value(RUN_VALUE)
}
