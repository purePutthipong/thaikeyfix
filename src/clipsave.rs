//! "Save clipboard image to PNG" — an entry on the Explorer context menu you
//! get when right-clicking the EMPTY BACKGROUND of a folder. Picking it saves
//! whatever image is on the clipboard (a PrtScn screenshot, a copied picture)
//! into that folder as `clip_YYYYMMDD_HHMMSS.png`.
//!
//! The menu lives in the registry under HKEY_CURRENT_USER (per-user, no admin
//! rights needed) and points back at this same exe with the
//! `--save-clipboard-png "<folder>"` argument. Explorer substitutes `%V` with
//! the folder that was right-clicked.

use std::io::BufWriter;
use std::path::{Path, PathBuf};

use arboard::Clipboard;
use winapi::um::minwinbase::SYSTEMTIME;
use winapi::um::sysinfoapi::GetLocalTime;

/// Text shown on the Explorer context menu.
pub const MENU_TEXT: &str = "Save clipboard image to PNG";

/// Our entry under the folder-background context menu (HKCU = per-user).
const SHELL_KEY: &str = r"Software\Classes\Directory\Background\shell\thaikeyfix.SaveClipPng";

/// Where thaikeyfix keeps its own settings.
const PREF_KEY: &str = r"Software\thaikeyfix";
const PREF_DISABLED: &str = "folder_menu_disabled";

/// Save the clipboard image into `dir`. Returns the created file's path.
pub fn save_clipboard_png(dir: &Path) -> Result<PathBuf, String> {
    let mut clipboard =
        Clipboard::new().map_err(|e| format!("Could not open the clipboard: {e}"))?;
    let img = clipboard.get_image().map_err(|_| {
        "No image in the clipboard.\n\n\
         Copy an image first — press PrtScn for a screenshot, or copy a \
         picture from a document or browser — then right-click and try again.\n\n\
         (Note: copying an image FILE in Explorer copies the file, not the \
         image itself; open the image and copy it instead.)"
            .to_string()
    })?;

    // arboard hands us tightly-packed RGBA rows; sanity-check before encoding.
    let expected = img.width * img.height * 4;
    if img.bytes.len() != expected {
        return Err(format!(
            "Unexpected clipboard image data ({}x{}, {} bytes).",
            img.width,
            img.height,
            img.bytes.len()
        ));
    }

    let path = unique_path(dir);
    let file = std::fs::File::create(&path)
        .map_err(|e| format!("Cannot create {}:\n{e}", path.display()))?;
    let mut enc = png::Encoder::new(BufWriter::new(file), img.width as u32, img.height as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().map_err(|e| format!("PNG encode error: {e}"))?;
    writer
        .write_image_data(&img.bytes)
        .map_err(|e| format!("PNG encode error: {e}"))?;
    writer.finish().map_err(|e| format!("PNG encode error: {e}"))?;
    Ok(path)
}

/// Local time as `YYYYMMDD_HHMMSS` for the file name.
fn timestamp() -> String {
    let mut st: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut st) };
    format!(
        "{:04}{:02}{:02}_{:02}{:02}{:02}",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
    )
}

/// `clip_<timestamp>.png`, adding `_2`, `_3`, ... if it already exists
/// (possible when saving twice within the same second).
fn unique_path(dir: &Path) -> PathBuf {
    let base = format!("clip_{}", timestamp());
    let mut path = dir.join(format!("{base}.png"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{base}_{n}.png"));
        n += 1;
    }
    path
}

/// Register (or refresh) the context-menu entry, pointing at THIS exe.
/// Called on every normal start, so if the exe is moved the menu follows it.
pub fn install_menu() -> std::io::Result<()> {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    let exe = std::env::current_exe()?;
    let exe = exe.to_string_lossy();
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = hkcu.create_subkey(SHELL_KEY)?;
    key.set_value("", &MENU_TEXT)?;
    let (cmd, _) = hkcu.create_subkey(format!(r"{SHELL_KEY}\command"))?;
    cmd.set_value("", &format!("\"{exe}\" --save-clipboard-png \"%V\""))?;
    Ok(())
}

/// Remove the context-menu entry.
pub fn uninstall_menu() -> std::io::Result<()> {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(SHELL_KEY)
}

/// Has the user turned the folder menu off from the tray? (Persisted, so an
/// app restart doesn't silently re-install it against their wishes.)
pub fn folder_menu_disabled() -> bool {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(PREF_KEY)
        .and_then(|k| k.get_value::<u32, _>(PREF_DISABLED))
        .map(|v| v == 1)
        .unwrap_or(false)
}

pub fn set_folder_menu_disabled(disabled: bool) -> std::io::Result<()> {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(PREF_KEY)?;
    key.set_value(PREF_DISABLED, &u32::from(disabled))
}
