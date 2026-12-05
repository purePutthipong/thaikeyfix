//! Persisted on/off preferences under HKCU\Software\thaikeyfix
//! (per-user, no admin rights). Missing values fall back to the default.

use winreg::{enums::HKEY_CURRENT_USER, RegKey};

const PREF_KEY: &str = r"Software\thaikeyfix";

pub fn get_bool(name: &str, default: bool) -> bool {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(PREF_KEY)
        .and_then(|key| key.get_value::<u32, _>(name))
        .map(|value| value != 0)
        .unwrap_or(default)
}

pub fn set_bool(name: &str, value: bool) -> std::io::Result<()> {
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(PREF_KEY)?;
    key.set_value(name, &u32::from(value))
}
