// Hide the console window in release builds so this runs silently in the
// background. In debug builds the console stays so you can see log output.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod clipguard;
mod clipsave;
mod layout;
mod prefs;
mod startup;

use std::{
    error::Error,
    mem,
    path::PathBuf,
    ptr,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

use enigo::{Direction, Enigo, Key, Keyboard, Settings};
use tray_icon::{
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    Icon, TrayIconBuilder,
};
use winapi::shared::minwindef::{HKL, LPARAM};
use winapi::shared::winerror::ERROR_ALREADY_EXISTS;
use winapi::um::errhandlingapi::GetLastError;
use winapi::um::processthreadsapi::GetCurrentThreadId;
use winapi::um::synchapi::CreateMutexW;
use winapi::um::utilapiset::Beep;
use winapi::um::winuser::{
    DispatchMessageW, GetAsyncKeyState, GetForegroundWindow, GetGUIThreadInfo, GetKeyboardLayout,
    GetKeyboardLayoutList, GetMessageW, GetWindowThreadProcessId, MessageBoxW, PostMessageW,
    PostThreadMessageW, RegisterHotKey, TranslateMessage, GUITHREADINFO, MB_ICONINFORMATION, MB_OK,
    MSG, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT, VK_SPACE, WM_APP, WM_HOTKEY,
    WM_INPUTLANGCHANGEREQUEST,
};

/// Debug-only logging: prints in `cargo run` (debug builds), compiles to nothing
/// in `--release`, which has no console anyway.
macro_rules! dlog {
    ($($arg:tt)*) => {{
        #[cfg(debug_assertions)]
        {
            eprintln!($($arg)*);
        }
    }};
}

type AnyResult<T> = Result<T, Box<dyn Error>>;

const SIGNATURE: &str = "nitichote@dev";
const FORK_NOTE: &str = "fork: purePutthipong";

// Fork change: upstream used Ctrl+` and Ctrl+1, which RegisterHotKey steals
// from every app (VS Code's terminal toggle, Chrome's first tab, Excel's
// Format Cells...). Ctrl+Alt+Space is unused by those.
const HOTKEY_ID_AUTO: i32 = 1; // fix the word before the cursor
const HOTKEY_ID_SELECT: i32 = 2; // fix the highlighted text
const HOTKEY_AUTO_LABEL: &str = "Ctrl+Alt+Space";
const HOTKEY_SELECT_LABEL: &str = "Ctrl+Alt+Shift+Space";
const MOD_ALT: u32 = 0x0001;
const MOD_CONTROL: u32 = 0x0002;
const MOD_SHIFT: u32 = 0x0004;
const MOD_NOREPEAT: u32 = 0x4000;
const VK_OEM_3: i32 = 0xC0; // the ` / ~ key (Thai legacy language toggle)

// Language-switch sound: high pitch for English, low pitch for Thai.
const BEEP_EN_HZ: u32 = 1400;
const BEEP_TH_HZ: u32 = 550;
const BEEP_MS: u32 = 120;
// Short, low "nothing happened" tone when a hotkey press converts nothing.
const FAIL_BEEP_HZ: u32 = 250;
const FAIL_BEEP_MS: u32 = 70;

const LANG_THAI_PRIMARY: usize = 0x1E; // PRIMARYLANGID of Thai (locale 0x041E)
const LANG_ENGLISH_PRIMARY: usize = 0x09; // PRIMARYLANGID of English
const LAYOUT_POLL_MS: u64 = 30; // how often the watcher checks keys + layout
const GESTURE_WINDOW_MS: u64 = 1000; // how long after a switch-key press a beep is allowed

const COPY_POLL_MS: u64 = 20; // how often to check whether Ctrl+C landed
const COPY_POLL_TRIES: u32 = 40; // ~0.8 s before giving up
const KEY_SETTLE_MS: u64 = 30; // pause after simulated navigation keys
const PASTE_SETTLE_MS: u64 = 400; // Word reads the clipboard a beat after Ctrl+V
const SELECT_FIX_ATTEMPTS: u32 = 3; // tries to line the selection up with the word

const PREF_SOUND: &str = "sound_enabled"; // fork: off by default, remembered

// Thread message the watcher posts to the main thread whenever the current
// keyboard language changes (wParam: 1 = Thai, 0 = English), so the tray icon
// can be swapped there — the tray icon must be touched from its own thread.
const WM_APP_LANGUAGE: u32 = WM_APP + 1;

struct TrayItems {
    pause: MenuItem,
    sound: MenuItem,
    folder_menu: MenuItem,
    autostart: MenuItem,
    about: MenuItem,
    quit: MenuItem,
}

fn main() {
    // CLI mode: Explorer's right-click menu invokes this same exe with
    // `--save-clipboard-png "<folder>"`. Do the one job and exit.
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--save-clipboard-png") {
        run_save_clipboard(args.get(2).map(String::as_str));
        return;
    }

    // Single instance: if thaikeyfix is already running, exit quietly. The OS
    // destroys the mutex when the owning process exits.
    let _instance_mutex = unsafe {
        let handle = CreateMutexW(
            ptr::null_mut(),
            0,
            wide("Local\\thaikeyfix.single_instance").as_ptr(),
        );
        if GetLastError() == ERROR_ALREADY_EXISTS {
            eprintln!("thaikeyfix is already running (check the tray icon). Exiting.");
            return;
        }
        handle // held for the lifetime of the process
    };

    sync_folder_menu();
    // While autostart is on, keep the Run-key entry pointing at this exe.
    if startup::autostart_enabled() {
        if let Err(e) = startup::enable_autostart() {
            eprintln!("could not refresh the autostart entry: {e}");
        }
    }

    if !register_hotkeys() {
        eprintln!("No hotkeys available. Exiting.");
        return;
    }

    let sound_on = Arc::new(AtomicBool::new(prefs::get_bool(PREF_SOUND, false)));
    let paused = Arc::new(AtomicBool::new(false));
    let items = build_tray_items(sound_on.load(Ordering::Relaxed));
    let tray = build_tray(&items);

    eprintln!("thaikeyfix is running.");
    eprintln!("  - {HOTKEY_AUTO_LABEL}: fix the word just before the cursor.");
    eprintln!("  - {HOTKEY_SELECT_LABEL}: fix the text you highlighted.");

    let main_tid = unsafe { GetCurrentThreadId() };
    spawn_language_sound_watcher(Arc::clone(&sound_on), Arc::clone(&paused), main_tid);
    run_message_loop(&items, tray.as_ref(), &paused, &sound_on);
}

/// Register both global hotkeys; warn with a popup about any that are taken.
/// Returns false when neither could be registered.
fn register_hotkeys() -> bool {
    let register = |id: i32, mods: u32| unsafe {
        RegisterHotKey(ptr::null_mut(), id, mods | MOD_NOREPEAT, VK_SPACE as u32) != 0
    };
    let ok_auto = register(HOTKEY_ID_AUTO, MOD_CONTROL | MOD_ALT);
    let ok_select = register(HOTKEY_ID_SELECT, MOD_CONTROL | MOD_ALT | MOD_SHIFT);
    if !ok_auto || !ok_select {
        let mut m = String::from(
            "thaikeyfix could not register these hotkeys — another program on this PC may already use them:\n\n",
        );
        if !ok_auto {
            m.push_str(&format!("   - {HOTKEY_AUTO_LABEL}   (fix last word)\n"));
        }
        if !ok_select {
            m.push_str(&format!("   - {HOTKEY_SELECT_LABEL}   (fix selection)\n"));
        }
        show_message(&m);
    }
    ok_auto || ok_select
}

fn build_tray_items(sound_on: bool) -> TrayItems {
    TrayItems {
        pause: MenuItem::new("Pause", true, None),
        sound: MenuItem::new(sound_text(sound_on), true, None),
        folder_menu: MenuItem::new(folder_menu_text(clipsave::folder_menu_enabled()), true, None),
        autostart: MenuItem::new(autostart_text(startup::autostart_enabled()), true, None),
        about: MenuItem::new("About...", true, None),
        quit: MenuItem::new("Quit thaikeyfix", true, None),
    }
}

/// System-tray icon (next to the clock): blue "ท" for Thai, green "E" for
/// English, with a right-click menu.
fn build_tray(items: &TrayItems) -> Option<tray_icon::TrayIcon> {
    let menu = Menu::new();
    let sig_item = MenuItem::new(format!("thaikeyfix  •  {SIGNATURE}  •  {FORK_NOTE}"), false, None);
    let _ = menu.append_items(&[
        &sig_item,
        &PredefinedMenuItem::separator(),
        &items.pause,
        &items.sound,
        &items.folder_menu,
        &items.autostart,
        &items.about,
        &items.quit,
    ]);
    TrayIconBuilder::new()
        .with_tooltip(format!(
            "thaikeyfix — {HOTKEY_AUTO_LABEL} (last word) / {HOTKEY_SELECT_LABEL} (selection)"
        ))
        .with_icon(lang_icon(foreground_lang().1))
        .with_menu(Box::new(menu))
        .build()
        .map_err(|e| eprintln!("could not create tray icon: {e}"))
        .ok()
}

fn run_message_loop(
    items: &TrayItems,
    tray: Option<&tray_icon::TrayIcon>,
    paused: &AtomicBool,
    sound_on: &AtomicBool,
) {
    let menu_channel = MenuEvent::receiver();
    let mut msg: MSG = unsafe { mem::zeroed() };
    loop {
        // Blocks until a message arrives. Returns 0 on WM_QUIT, -1 on error.
        let ret = unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) };
        if ret == 0 || ret == -1 {
            break;
        }
        if msg.message == WM_APP_LANGUAGE {
            if let Some(t) = tray {
                let _ = t.set_icon(Some(lang_icon(msg.wParam != 0)));
            }
        } else if msg.message == WM_HOTKEY {
            if !paused.load(Ordering::Relaxed) {
                handle_hotkey(msg.wParam as i32);
            }
        } else {
            // Let the tray icon's hidden window process its messages.
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if let Ok(event) = menu_channel.try_recv() {
            if !handle_menu_event(&event, items, paused, sound_on) {
                break;
            }
        }
    }
}

/// Run one hotkey; a low beep tells the user when nothing was converted.
fn handle_hotkey(id: i32) {
    let result = match id {
        HOTKEY_ID_AUTO => handle_auto(),
        HOTKEY_ID_SELECT => handle_selection(),
        _ => return,
    };
    match result {
        Ok(true) => {}
        Ok(false) => fail_beep(),
        Err(e) => {
            eprintln!("conversion error: {e}");
            fail_beep();
        }
    }
}

/// Handle a tray-menu click. Returns false when the app should quit.
fn handle_menu_event(
    event: &MenuEvent,
    items: &TrayItems,
    paused: &AtomicBool,
    sound_on: &AtomicBool,
) -> bool {
    if event.id == *items.quit.id() {
        return false;
    }
    if event.id == *items.about.id() {
        show_about();
    } else if event.id == *items.pause.id() {
        let now = !paused.load(Ordering::Relaxed);
        paused.store(now, Ordering::Relaxed);
        items.pause.set_text(if now { "Resume" } else { "Pause" });
    } else if event.id == *items.sound.id() {
        let now = !sound_on.load(Ordering::Relaxed);
        sound_on.store(now, Ordering::Relaxed);
        if let Err(e) = prefs::set_bool(PREF_SOUND, now) {
            eprintln!("could not save the sound setting: {e}");
        }
        items.sound.set_text(sound_text(now));
        if now {
            unsafe {
                Beep(BEEP_EN_HZ, 80); // confirmation chirp / speaker check
            }
        }
    } else if event.id == *items.folder_menu.id() {
        toggle_folder_menu(&items.folder_menu);
    } else if event.id == *items.autostart.id() {
        toggle_autostart(&items.autostart);
    }
    true
}

/// Install or remove the Explorer folder menu to match the saved preference
/// (fork: opt-in, off unless turned on from the tray).
fn sync_folder_menu() {
    let result = if clipsave::folder_menu_enabled() {
        clipsave::install_menu()
    } else {
        clipsave::uninstall_menu()
    };
    if let Err(e) = result {
        eprintln!("could not update the folder context menu: {e}");
    }
}

fn toggle_folder_menu(item: &MenuItem) {
    let enable = !clipsave::folder_menu_enabled();
    let result = clipsave::set_folder_menu_enabled(enable).and_then(|_| {
        if enable {
            clipsave::install_menu()
        } else {
            clipsave::uninstall_menu()
        }
    });
    match result {
        Ok(()) => item.set_text(folder_menu_text(enable)),
        Err(e) => {
            eprintln!("folder menu toggle failed: {e}");
            fail_beep();
        }
    }
}

fn toggle_autostart(item: &MenuItem) {
    let enable = !startup::autostart_enabled();
    let result = if enable {
        startup::enable_autostart()
    } else {
        startup::disable_autostart()
    };
    match result {
        Ok(()) => item.set_text(autostart_text(enable)),
        Err(e) => {
            eprintln!("autostart toggle failed: {e}");
            fail_beep();
        }
    }
}

fn sound_text(on: bool) -> &'static str {
    if on {
        "Language sound: On"
    } else {
        "Language sound: Off"
    }
}

fn folder_menu_text(on: bool) -> &'static str {
    if on {
        "Folder menu (save clipboard PNG): On"
    } else {
        "Folder menu (save clipboard PNG): Off"
    }
}

fn autostart_text(on: bool) -> &'static str {
    if on {
        "Start with Windows: On"
    } else {
        "Start with Windows: Off"
    }
}

/// Play a short beep when the user PRESSES a language-switch key and the
/// keyboard language really changes — pitched by the NEW language. Also keeps
/// the tray icon in step with the language of the focused window.
fn spawn_language_sound_watcher(sound_on: Arc<AtomicBool>, paused: Arc<AtomicBool>, main_tid: u32) {
    thread::spawn(move || {
        let mut last_thai = foreground_lang().1;
        let mut icon_thai = last_thai; // what the tray icon currently shows
        let mut gesture_at: Option<Instant> = None;
        loop {
            thread::sleep(Duration::from_millis(LAYOUT_POLL_MS));
            if switch_gesture_down() {
                gesture_at = Some(Instant::now());
            }
            let (hwnd, thai) = foreground_lang();
            if hwnd == 0 {
                continue; // no foreground window (e.g. the secure desktop)
            }
            if thai != icon_thai {
                icon_thai = thai;
                unsafe {
                    PostThreadMessageW(main_tid, WM_APP_LANGUAGE, usize::from(thai), 0);
                }
            }
            let changed = thai != last_thai;
            last_thai = thai;
            let armed = gesture_at
                .map_or(false, |t| t.elapsed() <= Duration::from_millis(GESTURE_WINDOW_MS));
            if changed && armed && sound_on.load(Ordering::Relaxed) && !paused.load(Ordering::Relaxed)
            {
                gesture_at = None; // one beep per key press
                let hz = if thai { BEEP_TH_HZ } else { BEEP_EN_HZ };
                unsafe {
                    Beep(hz, BEEP_MS);
                }
            }
        }
    });
}

/// True while any language-switch key gesture is physically down: the `
/// (grave) key without Ctrl, Alt+Shift, Ctrl+Shift, or Win+Space. A gesture
/// alone never beeps — the language must also change.
fn switch_gesture_down() -> bool {
    // 0x8000 = down right now; bit 0 = was pressed since the previous poll.
    let down = |vk: i32| {
        let s = unsafe { GetAsyncKeyState(vk) } as u16;
        s & 0x8001 != 0
    };
    let ctrl = down(VK_CONTROL);
    let shift = down(VK_SHIFT);
    let alt = down(VK_MENU);
    let win = down(VK_LWIN) || down(VK_RWIN);
    (down(VK_OEM_3) && !ctrl) || (alt && shift) || (ctrl && shift) || (win && down(VK_SPACE))
}

/// The keyboard language of the window the user is typing in right now.
/// Returns (window handle as usize, is_thai); (0, false) when no reliable
/// reading is available this instant — callers skip that tick.
fn foreground_lang() -> (usize, bool) {
    unsafe {
        let fore = GetForegroundWindow();
        if fore.is_null() {
            return (0, false);
        }
        let fore_tid = GetWindowThreadProcessId(fore, ptr::null_mut());
        // WinUI/UWP apps (Windows 11 Notepad...) keep the layout on the
        // thread of the FOCUSED child window, not the top-level frame.
        let mut tid = fore_tid;
        let mut gui: GUITHREADINFO = mem::zeroed();
        gui.cbSize = mem::size_of::<GUITHREADINFO>() as u32;
        if GetGUIThreadInfo(fore_tid, &mut gui) != 0 && !gui.hwndFocus.is_null() {
            tid = GetWindowThreadProcessId(gui.hwndFocus, ptr::null_mut());
        }
        let mut hkl = GetKeyboardLayout(tid);
        if hkl.is_null() && tid != fore_tid {
            hkl = GetKeyboardLayout(fore_tid);
        }
        if hkl.is_null() {
            return (0, false);
        }
        (fore as usize, primary_lang(hkl) == LANG_THAI_PRIMARY)
    }
}

/// Primary language id of a keyboard layout handle (low 10 bits of the low word).
fn primary_lang(hkl: HKL) -> usize {
    (hkl as usize & 0xFFFF) & 0x3FF
}

/// Fork addition: after a fix, switch the focused window to the language the
/// text was converted INTO, so the next words come out right. No-op if that
/// layout isn't installed or the window is already in it.
fn switch_layout_to(thai: bool) {
    if foreground_lang().1 == thai {
        return;
    }
    let Some(target) = installed_layout(thai) else {
        return;
    };
    unsafe {
        let fore = GetForegroundWindow();
        if fore.is_null() {
            return;
        }
        let fore_tid = GetWindowThreadProcessId(fore, ptr::null_mut());
        let mut gui: GUITHREADINFO = mem::zeroed();
        gui.cbSize = mem::size_of::<GUITHREADINFO>() as u32;
        let hwnd = if GetGUIThreadInfo(fore_tid, &mut gui) != 0 && !gui.hwndFocus.is_null() {
            gui.hwndFocus
        } else {
            fore
        };
        PostMessageW(hwnd, WM_INPUTLANGCHANGEREQUEST, 0, target as LPARAM);
    }
}

/// The installed keyboard layout for Thai or English, if any.
fn installed_layout(thai: bool) -> Option<HKL> {
    let want = if thai { LANG_THAI_PRIMARY } else { LANG_ENGLISH_PRIMARY };
    unsafe {
        let count = GetKeyboardLayoutList(0, ptr::null_mut());
        if count <= 0 {
            return None;
        }
        let mut list: Vec<HKL> = vec![ptr::null_mut(); count as usize];
        let got = GetKeyboardLayoutList(count, list.as_mut_ptr());
        list.truncate(got.max(0) as usize);
        list.into_iter().find(|&hkl| primary_lang(hkl) == want)
    }
}

/// Popup used for warnings and the About box.
fn show_message(msg: &str) {
    unsafe {
        MessageBoxW(
            ptr::null_mut(),
            wide(msg).as_ptr(),
            wide("thaikeyfix").as_ptr(),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

fn fail_beep() {
    unsafe {
        Beep(FAIL_BEEP_HZ, FAIL_BEEP_MS);
    }
}

/// Explorer passes the folder as `"%V"`. For a drive root (`C:\`) the trailing
/// backslash escapes the closing quote, so the argument arrives as `C:"`.
/// Folder names cannot contain `"`, so a trailing quote always means that.
fn normalize_dir_arg(arg: &str) -> PathBuf {
    match arg.strip_suffix('"') {
        Some(stem) => PathBuf::from(format!("{stem}\\")),
        None => PathBuf::from(arg),
    }
}

/// `--save-clipboard-png "<folder>"`: save the clipboard image as a PNG in
/// that folder, give feedback, and exit.
fn run_save_clipboard(dir: Option<&str>) {
    let dir = dir
        .map(normalize_dir_arg)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));
    match clipsave::save_clipboard_png(&dir) {
        Ok(_path) => {
            dlog!("[clipsave] saved {}", _path.display());
            unsafe {
                Beep(1000, 80);
            }
        }
        Err(msg) => show_message(&msg),
    }
}

fn show_about() {
    show_message(&format!(
        "thaikeyfix\nThai <-> English keyboard-layout fixer\n\n\
         {HOTKEY_AUTO_LABEL} : fix the word just before the cursor\n\
         {HOTKEY_SELECT_LABEL} : fix the highlighted text\n\
         Low beep = nothing was converted\n\n\
         Made by {SIGNATURE}\n{FORK_NOTE} (clipboard-safe, no admin mode)"
    ));
}

/// UTF-16, null-terminated, for the wide Win32 APIs.
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Decode one of the 32x32 PNG icons embedded in the exe into a tray icon.
fn load_icon(bytes: &[u8]) -> Icon {
    let decoder = png::Decoder::new(bytes);
    let mut reader = decoder.read_info().expect("bad embedded icon");
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).expect("bad embedded icon");
    buf.truncate(info.buffer_size());
    Icon::from_rgba(buf, info.width, info.height).expect("bad embedded icon")
}

fn lang_icon(thai: bool) -> Icon {
    if thai {
        load_icon(include_bytes!("../assets/icon_th.png"))
    } else {
        load_icon(include_bytes!("../assets/icon_en.png"))
    }
}

/// Save the whole clipboard, run `work`, then put the clipboard back exactly
/// as it was — also when `work` fails.
fn with_saved_clipboard<F>(work: F) -> AnyResult<bool>
where
    F: FnOnce() -> AnyResult<bool>,
{
    let saved = clipguard::snapshot()?;
    let result = work();
    let restored = clipguard::restore(&saved);
    let done = result?;
    restored?;
    Ok(done)
}

/// Ctrl+Alt+Shift+Space : convert whatever the user has already highlighted.
fn handle_selection() -> AnyResult<bool> {
    dlog!("[selection] hotkey fired");
    wait_for_hotkey_release();
    let mut enigo = Enigo::new(&Settings::default())?;
    with_saved_clipboard(|| {
        let selected = copy_selection(&mut enigo);
        if selected.is_empty() {
            return Ok(false);
        }
        let converted = layout::convert(&selected);
        if converted == selected {
            return Ok(false);
        }
        paste_text(&mut enigo, &converted)?;
        switch_layout_to(!selected.chars().any(layout::is_thai));
        Ok(true)
    })
}

/// Ctrl+Alt+Space : no selection needed. Reads the current line up to the
/// cursor, finds the trailing same-script word, selects exactly it, verifies
/// the selection and converts it.
fn handle_auto() -> AnyResult<bool> {
    dlog!("[auto] hotkey fired");
    wait_for_hotkey_release();
    let mut enigo = Enigo::new(&Settings::default())?;
    with_saved_clipboard(|| {
        select_to_line_start(&mut enigo);
        let line = copy_selection(&mut enigo);
        if line.is_empty() {
            // Nothing before the cursor (or nothing copied): no selection to
            // collapse, so don't press Right — it would move the caret.
            return Ok(false);
        }
        press(&mut enigo, Key::RightArrow); // collapse back to the caret
        let run = trailing_run(&line);
        if run.is_empty() {
            return Ok(false);
        }
        let Some(replacement) = select_run_verified(&mut enigo, &run) else {
            return Ok(false);
        };
        paste_text(&mut enigo, &replacement)?;
        switch_layout_to(!run.chars().any(layout::is_thai));
        Ok(true)
    })
}

/// Select the `run` that ends at the caret and return the text to paste.
///
/// Upstream pressed Shift+Left once per character, but editors move the caret
/// over a Thai consonant together with its upper/lower vowel and tone marks,
/// so Thai runs were over-selected and the character before the word got
/// replaced too. Here we start from a caret-stop estimate, copy the selection
/// to check it, and widen it if it is short. If the editor selected extra
/// text in front (e.g. the space a leading Thai mark sits on), that text is
/// kept by pasting it back in front of the converted word.
fn select_run_verified(enigo: &mut Enigo, run: &str) -> Option<String> {
    shift_left(enigo, caret_stops_guess(run));
    for _ in 0..SELECT_FIX_ATTEMPTS {
        let selected = copy_selection(enigo);
        if let Some(replacement) = replacement_for(&selected, run) {
            return Some(replacement);
        }
        if selected.is_empty() || !run.ends_with(selected.as_str()) {
            break; // not a piece of our word: give up safely
        }
        shift_left(enigo, 1); // selection too short: widen by one caret stop
    }
    press(enigo, Key::RightArrow); // drop the selection, leave text untouched
    None
}

/// What to paste over `selected`: any extra text the editor included in front
/// of `run`, followed by `run` converted. None if `selected` doesn't end with
/// the whole run, or if converting changes nothing.
fn replacement_for(selected: &str, run: &str) -> Option<String> {
    let prefix = selected.strip_suffix(run)?;
    let converted = layout::convert(run);
    if converted == run {
        return None;
    }
    Some(format!("{prefix}{converted}"))
}

/// Thai vowel/tone marks that sit above or below a consonant (no caret stop
/// of their own in editors).
fn is_thai_combining(c: char) -> bool {
    matches!(c, '\u{0E31}' | '\u{0E34}'..='\u{0E3A}' | '\u{0E47}'..='\u{0E4E}')
}

/// How many Shift+Left presses should cover `run` in a typical editor.
fn caret_stops_guess(run: &str) -> usize {
    run.chars().filter(|&c| !is_thai_combining(c)).count().max(1)
}

/// Put `text` on the clipboard (hidden from Win+V history) and paste it.
fn paste_text(enigo: &mut Enigo, text: &str) -> AnyResult<()> {
    dlog!("[paste] {text:?}");
    clipguard::set_text_private(text)?;
    thread::sleep(Duration::from_millis(60));
    send_ctrl_combo(enigo, 'v');
    // Word (and some other apps) read the clipboard a beat AFTER Ctrl+V; the
    // caller restores the old clipboard after this returns.
    thread::sleep(Duration::from_millis(PASTE_SETTLE_MS));
    Ok(())
}

/// Which language a character belongs to for run detection.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Script {
    Thai,
    Latin,
}

/// Thai block -> Thai; whitespace -> None (stops a run); everything else -> Latin.
fn script_of(c: char) -> Option<Script> {
    if layout::is_thai(c) {
        Some(Script::Thai)
    } else if c.is_whitespace() {
        None
    } else {
        Some(Script::Latin)
    }
}

/// The trailing run of same-script, non-whitespace characters in `line`.
/// E.g. "hello mflv[" -> "mflv[". Stops at a space or a Thai/Latin change.
fn trailing_run(line: &str) -> String {
    let mut out: Vec<char> = Vec::new();
    let mut target: Option<Script> = None;
    for c in line.chars().rev() {
        match script_of(c) {
            None => break,
            Some(s) => match target {
                None => {
                    target = Some(s);
                    out.push(c);
                }
                Some(t) if s == t => out.push(c),
                Some(_) => break,
            },
        }
    }
    out.reverse();
    out.into_iter().collect()
}

fn press(enigo: &mut Enigo, key: Key) {
    let _ = enigo.key(key, Direction::Click);
    thread::sleep(Duration::from_millis(KEY_SETTLE_MS));
}

/// Press Ctrl + <key> + release Ctrl.
fn send_ctrl_combo(enigo: &mut Enigo, key: char) {
    let _ = enigo.key(Key::Control, Direction::Press);
    let _ = enigo.key(Key::Unicode(key), Direction::Click);
    let _ = enigo.key(Key::Control, Direction::Release);
}

/// Extend the selection `n` caret stops to the left.
fn shift_left(enigo: &mut Enigo, n: usize) {
    let _ = enigo.key(Key::Shift, Direction::Press);
    for _ in 0..n {
        let _ = enigo.key(Key::LeftArrow, Direction::Click);
    }
    let _ = enigo.key(Key::Shift, Direction::Release);
    thread::sleep(Duration::from_millis(KEY_SETTLE_MS));
}

/// Select from the caret back to the start of the current line: Shift+Home.
fn select_to_line_start(enigo: &mut Enigo) {
    let _ = enigo.key(Key::Shift, Direction::Press);
    let _ = enigo.key(Key::Home, Direction::Click);
    let _ = enigo.key(Key::Shift, Direction::Release);
    thread::sleep(Duration::from_millis(20));
}

/// Copy the current selection. Watches the clipboard sequence number to know
/// when Ctrl+C has landed, so stale contents are never read and no sentinel
/// text is ever written. Returns "" if nothing was copied.
fn copy_selection(enigo: &mut Enigo) -> String {
    let before = clipguard::sequence();
    send_ctrl_combo(enigo, 'c');
    for _ in 0..COPY_POLL_TRIES {
        thread::sleep(Duration::from_millis(COPY_POLL_MS));
        if clipguard::sequence() == before {
            continue;
        }
        if let Some(text) = clipguard::get_text() {
            return text;
        }
    }
    String::new()
}

/// Wait until the hotkey's keys are physically released (up to ~1 s), so
/// simulated keystrokes don't combine with keys the user still holds.
fn wait_for_hotkey_release() {
    let down = |vk: i32| unsafe { GetAsyncKeyState(vk) } as u16 & 0x8000 != 0;
    for _ in 0..100 {
        if !down(VK_MENU) && !down(VK_CONTROL) && !down(VK_SHIFT) && !down(VK_SPACE) {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trailing_run_stops_at_space_and_script_change() {
        assert_eq!(trailing_run("hello mflv["), "mflv[");
        assert_eq!(trailing_run("ฉันชอบl;ylfu"), "l;ylfu");
        assert_eq!(trailing_run("abc "), "");
        assert_eq!(trailing_run(""), "");
    }

    #[test]
    fn caret_stops_skip_thai_marks() {
        assert_eq!(caret_stops_guess("l;ylfu"), 6);
        assert_eq!(caret_stops_guess("สวัสดี"), 4);
        assert_eq!(caret_stops_guess("้ำสสน"), 4); // "hello" typed in Thai mode
    }

    #[test]
    fn replacement_converts_and_keeps_extra_prefix() {
        assert_eq!(replacement_for("l;ylfu", "l;ylfu").as_deref(), Some("สวัสดี"));
        // Editor also selected the space the leading tone mark sits on.
        assert_eq!(replacement_for(" ้ำสสน", "้ำสสน").as_deref(), Some(" hello"));
        // Selection shorter than the word: not usable yet.
        assert_eq!(replacement_for("ylfu", "l;ylfu"), None);
        // Whitespace only: converting changes nothing.
        assert_eq!(replacement_for("   ", "   "), None);
    }

    #[test]
    fn drive_root_argument_is_repaired() {
        assert_eq!(normalize_dir_arg("C:\""), PathBuf::from("C:\\"));
        assert_eq!(normalize_dir_arg(r"C:\Users\me"), PathBuf::from(r"C:\Users\me"));
    }
}
