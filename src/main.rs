// Hide the console window in release builds so this runs silently in the
// background. In debug builds the console stays so you can see log output.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod clipsave;
mod layout;
mod startup;

use std::{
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

use arboard::Clipboard;
use enigo::{Direction, Enigo, Key, Keyboard, Settings};
use tray_icon::{
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    Icon, TrayIconBuilder,
};
use winapi::shared::winerror::ERROR_ALREADY_EXISTS;
use winapi::um::errhandlingapi::GetLastError;
use winapi::um::handleapi::CloseHandle;
use winapi::um::processthreadsapi::GetCurrentThreadId;
use winapi::um::shellapi::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use winapi::um::synchapi::{CreateMutexW, WaitForSingleObject};
use winapi::um::utilapiset::Beep;
use winapi::um::winbase::INFINITE;
use winapi::um::winuser::{
    DispatchMessageW, GetAsyncKeyState, GetForegroundWindow, GetGUIThreadInfo, GetKeyboardLayout,
    GetMessageW, GetWindowThreadProcessId, MessageBoxW, PostThreadMessageW, RegisterHotKey,
    TranslateMessage, GUITHREADINFO, MB_ICONINFORMATION, MB_OK, MSG, VK_CONTROL, VK_LWIN, VK_MENU,
    VK_RWIN, VK_SHIFT, VK_SPACE, WM_APP, WM_HOTKEY,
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

const SIGNATURE: &str = "nitichote@dev";

const HOTKEY_ID_SELECT: i32 = 1; // Ctrl+`  -> convert the current selection
const HOTKEY_ID_AUTO: i32 = 2; // Ctrl+1  -> auto-grab the last same-script run
const MOD_CONTROL: u32 = 0x0002;
const MOD_NOREPEAT: u32 = 0x4000;
const VK_OEM_3: i32 = 0xC0; // the ` / ~ key, just above Tab
const VK_1: i32 = 0x31; // the main-row '1' key

// Language-switch sound: when the keyboard layout of the window you're typing
// in flips between Thai and English, play a short beep matching the NEW
// language — high pitch for English, low pitch for Thai.
const BEEP_EN_HZ: u32 = 1400; // English -> high tone
const BEEP_TH_HZ: u32 = 550; // Thai -> low tone
const BEEP_MS: u32 = 120; // beep length in milliseconds
const LANG_THAI_PRIMARY: usize = 0x1E; // PRIMARYLANGID of Thai (locale 0x041E)
const LAYOUT_POLL_MS: u64 = 30; // how often the watcher checks keys + layout
const GESTURE_WINDOW_MS: u64 = 1000; // how long after a switch-key press a beep is allowed

// Thread message the watcher posts to the main thread whenever the current
// keyboard language changes (wParam: 1 = Thai, 0 = English), so the tray icon
// can be swapped there — the tray icon must be touched from its own thread.
const WM_APP_LANGUAGE: u32 = WM_APP + 1;

// Posted back to the main thread after an elevated helper (UAC) finishes
// installing/removing the admin autostart task, so the tray menu text can be
// refreshed to whatever state actually resulted (the user may cancel UAC).
const WM_APP_STARTUP: u32 = WM_APP + 2;

fn main() {
    // CLI mode: Explorer's right-click menu invokes this same exe with
    // `--save-clipboard-png "<folder>"`. Do the one job and exit — no tray,
    // no hotkeys, and it doesn't conflict with the normal instance running.
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--save-clipboard-png") {
        run_save_clipboard(args.get(2).map(String::as_str));
        return;
    }
    // Elevated helper modes: the tray instance relaunches this exe through
    // UAC ("runas") with one of these flags to create/remove the
    // Task Scheduler entry that starts thaikeyfix as administrator at logon.
    match args.get(1).map(String::as_str) {
        Some("--install-admin-task") => {
            if let Err(e) = startup::install_admin_task() {
                show_error(&format!("Could not create the admin startup task:\n{e}"));
            }
            return;
        }
        Some("--remove-admin-task") => {
            if let Err(e) = startup::remove_admin_task() {
                show_error(&format!("Could not remove the admin startup task:\n{e}"));
            }
            return;
        }
        _ => {}
    }

    // Single instance: if thaikeyfix is already running, exit quietly instead
    // of popping a confusing "hotkey already in use" error. The OS destroys
    // the mutex automatically when the owning process exits, so a crashed
    // instance never blocks the next launch. (The CLI branch above is exempt
    // on purpose — the folder menu must work while the tray app runs.)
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

    // Register (or refresh) the Explorer folder menu, unless the user turned
    // it off from the tray. HKCU only — no admin prompt.
    if !clipsave::folder_menu_disabled() {
        if let Err(e) = clipsave::install_menu() {
            eprintln!("could not register the folder context menu: {e}");
        }
    }

    // Same refresh idea for autostart: while enabled, keep the Run-key entry
    // pointing at wherever this exe lives now.
    if startup::autostart_enabled() {
        if let Err(e) = startup::enable_autostart() {
            eprintln!("could not refresh the autostart entry: {e}");
        }
    }

    // Register two global hotkeys. hwnd = null ties them to this thread; the
    // WM_HOTKEY messages (distinguished by wParam = the id) arrive in the loop
    // below. We avoid Alt-based hotkeys because Alt drives Word's ribbon.
    let ok_select = unsafe {
        RegisterHotKey(ptr::null_mut(), HOTKEY_ID_SELECT, MOD_CONTROL | MOD_NOREPEAT, VK_OEM_3 as u32)
    };
    let ok_auto = unsafe {
        RegisterHotKey(ptr::null_mut(), HOTKEY_ID_AUTO, MOD_CONTROL | MOD_NOREPEAT, VK_1 as u32)
    };
    if ok_select == 0 {
        eprintln!("Failed to register Ctrl+` (another program may already own it).");
    }
    if ok_auto == 0 {
        eprintln!("Failed to register Ctrl+1 (another program may already own it).");
    }
    // Show a visible popup if a hotkey could not be registered. Release builds
    // have no console, so this is how a coworker learns a hotkey is taken.
    if ok_select == 0 || ok_auto == 0 {
        let mut m = String::from(
            "thaikeyfix could not register these hotkeys — another program on this PC may already use them:\n\n",
        );
        if ok_select == 0 {
            m.push_str("   - Ctrl + `   (selection mode)\n");
        }
        if ok_auto == 0 {
            m.push_str("   - Ctrl + 1   (auto mode)\n");
        }
        m.push_str("\nClose whatever uses that shortcut, or ask for a different hotkey.");
        unsafe {
            MessageBoxW(
                ptr::null_mut(),
                wide(&m).as_ptr(),
                wide("thaikeyfix").as_ptr(),
                MB_OK | MB_ICONINFORMATION,
            );
        }
    }
    if ok_select == 0 && ok_auto == 0 {
        eprintln!("No hotkeys available. Exiting.");
        return;
    }
    eprintln!(
        "Hotkey registration: Ctrl+` = {}, Ctrl+1 = {}",
        if ok_select != 0 { "OK" } else { "FAILED (already in use?)" },
        if ok_auto != 0 { "OK" } else { "FAILED (already in use?)" },
    );
    // Add a system-tray icon (next to the clock) with a right-click Quit, so
    // the app is visible and easy to stop even though it has no window.
    let tray_menu = Menu::new();
    // A disabled item shows the author's signature as static info text.
    let sig_item = MenuItem::new(format!("thaikeyfix  •  {SIGNATURE}"), false, None);
    let pause_item = MenuItem::new("Pause", true, None);
    let sound_item = MenuItem::new("Language sound: On", true, None);
    let folder_menu_item = MenuItem::new(
        if clipsave::folder_menu_disabled() {
            "Folder menu (save clipboard PNG): Off"
        } else {
            "Folder menu (save clipboard PNG): On"
        },
        true,
        None,
    );
    let autostart_item = MenuItem::new(startup_menu_text(startup::mode()), true, None);
    let about_item = MenuItem::new("About...", true, None);
    let quit_item = MenuItem::new("Quit thaikeyfix", true, None);
    let _ = tray_menu.append_items(&[
        &sig_item,
        &PredefinedMenuItem::separator(),
        &pause_item,
        &sound_item,
        &folder_menu_item,
        &autostart_item,
        &about_item,
        &quit_item,
    ]);
    let tray = match TrayIconBuilder::new()
        .with_tooltip(format!("thaikeyfix — Ctrl+` (selection) / Ctrl+1 (auto)  ({SIGNATURE})"))
        // Start with the icon matching the language you're in right now:
        // blue "ท" for Thai, green "E" for English.
        .with_icon(lang_icon(foreground_lang().1))
        .with_menu(Box::new(tray_menu))
        .build()
    {
        Ok(t) => Some(t),
        Err(e) => {
            eprintln!("could not create tray icon: {e}");
            None
        }
    };

    eprintln!("thaikeyfix is running.");
    eprintln!("  - Ctrl+`  : convert the text you have highlighted.");
    eprintln!("  - Ctrl+1  : no need to highlight — auto-grab the last word/run and convert it.");
    eprintln!("  - It auto-detects Thai vs English and swaps the layout.");
    eprintln!("  - Switching the keyboard language beeps: high = English, low = Thai.");
    eprintln!("  - Right-click the tray icon and choose Quit to stop it.");

    // Shared flags: the watcher thread reads these, the tray menu writes them.
    let paused = Arc::new(AtomicBool::new(false));
    let sound_on = Arc::new(AtomicBool::new(true));
    let main_tid = unsafe { GetCurrentThreadId() };
    spawn_language_sound_watcher(Arc::clone(&sound_on), Arc::clone(&paused), main_tid);

    let menu_channel = MenuEvent::receiver();
    let mut msg: MSG = unsafe { mem::zeroed() };
    loop {
        // Blocks until a message arrives. Returns 0 on WM_QUIT, -1 on error.
        let ret = unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) };
        if ret == 0 || ret == -1 {
            break;
        }
        if msg.message == WM_APP_LANGUAGE {
            // The watcher noticed the keyboard language changed: swap the
            // tray icon (blue "ท" = Thai, green "E" = English).
            if let Some(t) = &tray {
                let _ = t.set_icon(Some(lang_icon(msg.wParam != 0)));
            }
        } else if msg.message == WM_APP_STARTUP {
            // The elevated helper finished (or the user cancelled UAC):
            // show whatever startup state is actually registered now.
            let mode = startup::mode();
            autostart_item.set_text(startup_menu_text(mode));
            if mode == startup::StartupMode::OnAdmin {
                // The task covers future sign-ins; the instance running right
                // now is still non-elevated. Tell the user how to switch over
                // immediately if they need admin mode today.
                show_error(
                    "Admin startup is set — thaikeyfix will start as administrator \
                     automatically from your next sign-in.\n\nTo use admin mode right \
                     now: Quit thaikeyfix from this tray menu, then start it once \
                     from an administrator terminal (or just sign out and back in).",
                );
            }
        } else if msg.message == WM_HOTKEY {
            let result = if paused.load(Ordering::Relaxed) {
                Ok(()) // hotkeys ignored while paused
            } else {
                match msg.wParam as i32 {
                    HOTKEY_ID_SELECT => handle_selection(),
                    HOTKEY_ID_AUTO => handle_auto(),
                    _ => Ok(()),
                }
            };
            if let Err(e) = result {
                eprintln!("conversion error: {e}");
            }
        } else {
            // Let the tray icon's hidden window process its messages.
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        // Handle tray menu clicks.
        if let Ok(event) = menu_channel.try_recv() {
            if event.id == *quit_item.id() {
                break;
            } else if event.id == *about_item.id() {
                show_about();
            } else if event.id == *pause_item.id() {
                let now = !paused.load(Ordering::Relaxed);
                paused.store(now, Ordering::Relaxed);
                pause_item.set_text(if now { "Resume" } else { "Pause" });
            } else if event.id == *sound_item.id() {
                let now = !sound_on.load(Ordering::Relaxed);
                sound_on.store(now, Ordering::Relaxed);
                sound_item.set_text(if now {
                    "Language sound: On"
                } else {
                    "Language sound: Off"
                });
                if now {
                    // Confirmation chirp, and a quick way to verify the sound
                    // path (speaker/volume) actually works on this machine.
                    unsafe {
                        Beep(BEEP_EN_HZ, 80);
                    }
                }
            } else if event.id == *folder_menu_item.id() {
                let enable = clipsave::folder_menu_disabled(); // Off -> turn On
                let result = if enable {
                    clipsave::set_folder_menu_disabled(false)
                        .and_then(|_| clipsave::install_menu())
                } else {
                    clipsave::set_folder_menu_disabled(true)
                        .and_then(|_| clipsave::uninstall_menu())
                };
                match result {
                    Ok(()) => folder_menu_item.set_text(if enable {
                        "Folder menu (save clipboard PNG): On"
                    } else {
                        "Folder menu (save clipboard PNG): Off"
                    }),
                    Err(e) => eprintln!("folder menu toggle failed: {e}"),
                }
            } else if event.id == *autostart_item.id() {
                // Cycle Off -> On -> On (Administrator) -> Off. Steps that
                // touch the admin task need elevation, so they go through a
                // UAC-elevated helper; the menu text is refreshed when the
                // helper reports back (WM_APP_STARTUP) — the user may cancel.
                match startup::mode() {
                    startup::StartupMode::Off => {
                        match startup::enable_autostart() {
                            Ok(()) => autostart_item
                                .set_text(startup_menu_text(startup::StartupMode::On)),
                            Err(e) => eprintln!("autostart toggle failed: {e}"),
                        }
                    }
                    startup::StartupMode::On => {
                        spawn_elevated("--install-admin-task", main_tid);
                    }
                    startup::StartupMode::OnAdmin => {
                        spawn_elevated("--remove-admin-task", main_tid);
                    }
                }
            }
        }
    }
}

/// Play a short beep when the user PRESSES a language-switch key and the
/// keyboard language really changes — pitched by the NEW language (English =
/// high, Thai = low).
///
/// Two conditions must both hold, which kills every false-beep source:
///
/// 1. A switch gesture was pressed within the last second: the ` (grave) key
///    (Thai legacy toggle), Alt+Shift, Ctrl+Shift or Win+Space. Merely
///    clicking between windows / taskbar icons involves no such key, so the
///    focus-sync noise Windows produces when a window gains focus can never
///    beep on its own.
/// 2. The language of the foreground window actually changed. So typing a
///    normal ` character, or app shortcuts holding Ctrl+Shift, stay silent —
///    no language change follows them.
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
                // No foreground window (e.g. the secure desktop); skip.
                continue;
            }
            // The tray-icon indicator tracks the CURRENT language however it
            // changed (switch key OR focusing a window in the other
            // language) — unlike the beep, which needs a key gesture.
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
                dlog!(
                    "[sound] language switched -> {}",
                    if thai { "Thai (low beep)" } else { "English (high beep)" }
                );
                let hz = if thai { BEEP_TH_HZ } else { BEEP_EN_HZ };
                // Beep blocks for the duration, but only on this watcher
                // thread, so hotkey handling is unaffected.
                unsafe {
                    Beep(hz, BEEP_MS);
                }
            }
        }
    });
}

/// True while any language-switch key gesture is physically down: the `
/// (grave) key without Ctrl (Ctrl+` is our own hotkey), Alt+Shift,
/// Ctrl+Shift, or Win+Space. A gesture alone never beeps — the language must
/// also change — so over-matching here is harmless.
fn switch_gesture_down() -> bool {
    // 0x8000 = down right now; bit 0 = was pressed since the previous poll,
    // which catches a very quick tap between two polls.
    let down = |vk: i32| {
        let s = unsafe { GetAsyncKeyState(vk) } as u16;
        s & 0x8001 != 0
    };
    let ctrl = down(VK_CONTROL);
    let shift = down(VK_SHIFT);
    let alt = down(VK_MENU);
    let win = down(VK_LWIN) || down(VK_RWIN);
    (down(VK_OEM_3) && !ctrl)
        || (alt && shift)
        || (ctrl && shift)
        || (win && down(VK_SPACE))
}

/// The keyboard language of the window the user is typing in right now.
/// Returns (window handle as usize, is_thai). The handle is returned as a
/// plain usize so the watcher thread can keep it across iterations (a raw
/// HWND pointer is not Send). Returns (0, false) when no reliable reading is
/// available this instant — callers skip that tick.
fn foreground_lang() -> (usize, bool) {
    unsafe {
        let fore = GetForegroundWindow();
        if fore.is_null() {
            return (0, false);
        }
        let fore_tid = GetWindowThreadProcessId(fore, ptr::null_mut());

        // For WinUI/UWP apps (Windows 11 Notepad, Settings, Store apps...)
        // the language switch lands on the thread of the FOCUSED CHILD window
        // deep inside the frame — the top-level window's thread keeps a stale
        // layout forever. GetGUIThreadInfo tells us which window really has
        // keyboard focus; classic Win32 apps just report the same thread.
        let mut tid = fore_tid;
        let mut gui: GUITHREADINFO = mem::zeroed();
        gui.cbSize = mem::size_of::<GUITHREADINFO>() as u32;
        if GetGUIThreadInfo(fore_tid, &mut gui) != 0 && !gui.hwndFocus.is_null() {
            tid = GetWindowThreadProcessId(gui.hwndFocus, ptr::null_mut());
        }

        // The low word of the HKL is the language id; its low 10 bits are the
        // primary language.
        let mut hkl = GetKeyboardLayout(tid);
        if hkl.is_null() && tid != fore_tid {
            hkl = GetKeyboardLayout(fore_tid); // fall back to the frame thread
        }
        if hkl.is_null() {
            return (0, false); // no layout info this tick; skip it
        }
        let langid = hkl as usize & 0xFFFF;
        (fore as usize, langid & 0x3FF == LANG_THAI_PRIMARY)
    }
}

/// Tray-menu label for each startup mode.
fn startup_menu_text(mode: startup::StartupMode) -> &'static str {
    match mode {
        startup::StartupMode::Off => "Start with Windows: Off",
        startup::StartupMode::On => "Start with Windows: On",
        startup::StartupMode::OnAdmin => "Start with Windows: On (Administrator)",
    }
}

/// Relaunch this exe elevated (UAC "runas") with `flag`, wait for it to
/// finish on a background thread, then post WM_APP_STARTUP to the main
/// thread so the tray menu can show the resulting state. If the user cancels
/// the UAC prompt, ShellExecuteExW fails and we just report back unchanged.
fn spawn_elevated(flag: &'static str, main_tid: u32) {
    thread::spawn(move || {
        if let Ok(exe) = std::env::current_exe() {
            let exe_w = wide(&exe.to_string_lossy());
            let verb_w = wide("runas");
            let params_w = wide(flag);
            unsafe {
                let mut info: SHELLEXECUTEINFOW = mem::zeroed();
                info.cbSize = mem::size_of::<SHELLEXECUTEINFOW>() as u32;
                info.fMask = SEE_MASK_NOCLOSEPROCESS;
                info.lpVerb = verb_w.as_ptr();
                info.lpFile = exe_w.as_ptr();
                info.lpParameters = params_w.as_ptr();
                // nShow = 0 (SW_HIDE); the helper has no window anyway.
                if ShellExecuteExW(&mut info) != 0 && !info.hProcess.is_null() {
                    WaitForSingleObject(info.hProcess, INFINITE);
                    CloseHandle(info.hProcess);
                }
            }
        }
        unsafe {
            PostThreadMessageW(main_tid, WM_APP_STARTUP, 0, 0);
        }
    });
}

/// Small error popup (used by the elevated helper modes, which have no tray).
fn show_error(msg: &str) {
    unsafe {
        MessageBoxW(
            ptr::null_mut(),
            wide(msg).as_ptr(),
            wide("thaikeyfix").as_ptr(),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

/// `--save-clipboard-png "<folder>"`: save the clipboard image as a PNG in
/// that folder, give feedback, and exit.
fn run_save_clipboard(dir: Option<&str>) {
    let dir = dir
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));
    match clipsave::save_clipboard_png(&dir) {
        // Underscore-prefixed: dlog! compiles to nothing in release builds,
        // so without it the release build warns about an unused variable.
        Ok(_path) => {
            dlog!("[clipsave] saved {}", _path.display());
            // The new file appears in the folder immediately; a soft chirp is
            // enough confirmation — no popup to click away.
            unsafe {
                Beep(1000, 80);
            }
        }
        Err(msg) => unsafe {
            MessageBoxW(
                ptr::null_mut(),
                wide(&msg).as_ptr(),
                wide("thaikeyfix — Save clipboard image").as_ptr(),
                MB_OK | MB_ICONINFORMATION,
            );
        },
    }
}

/// Pop up a small About dialog carrying the author's signature.
fn show_about() {
    let text = format!(
        "thaikeyfix\nThai <-> English keyboard-layout fixer\n\nCtrl+`  : convert highlighted text\nCtrl+1  : auto-convert the last word (no need to highlight)\nLanguage switch : beep — high = English, low = Thai\nRight-click a folder background : Save clipboard image to PNG\n\nMade by {SIGNATURE}"
    );
    let title = "About thaikeyfix";
    unsafe {
        MessageBoxW(
            ptr::null_mut(),
            wide(&text).as_ptr(),
            wide(title).as_ptr(),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

/// UTF-16, null-terminated, for the wide Win32 APIs.
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Decode one of the 32x32 PNG icons embedded in the exe (assets/icon_*.png)
/// into a tray icon.
fn load_icon(bytes: &[u8]) -> Icon {
    let decoder = png::Decoder::new(bytes);
    let mut reader = decoder.read_info().expect("bad embedded icon");
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).expect("bad embedded icon");
    buf.truncate(info.buffer_size());
    Icon::from_rgba(buf, info.width, info.height).expect("bad embedded icon")
}

/// Tray icon for the current language: blue "ท" for Thai, green "E" for
/// English — a big, always-visible language indicator next to the clock.
fn lang_icon(thai: bool) -> Icon {
    if thai {
        load_icon(include_bytes!("../assets/icon_th.png"))
    } else {
        load_icon(include_bytes!("../assets/icon_en.png"))
    }
}

/// Ctrl+` : convert whatever the user has already highlighted.
fn handle_selection() -> Result<(), Box<dyn std::error::Error>> {
    dlog!("[selection] hotkey fired");
    // The user is probably still physically holding Ctrl and the ` key. If we
    // simulate keys now they collide with what's held down, so wait for the
    // hotkey to lift first.
    wait_for_modifiers_release();

    let mut enigo = Enigo::new(&Settings::default())?;
    let mut clipboard = Clipboard::new()?;

    // Remember the existing clipboard so we can restore it afterwards.
    let previous = clipboard.get_text().ok();

    // Copy the current selection (reliably; see copy_selection).
    let selected = copy_selection(&mut enigo, &mut clipboard);
    if selected.is_empty() {
        dlog!("[selection] nothing copied. Did you highlight text?");
        restore(&mut clipboard, previous);
        return Ok(());
    }
    dlog!("[selection] copied: {selected:?}");

    paste_converted(&mut enigo, &mut clipboard, &selected, previous)
}

/// Ctrl+1 : no selection needed. Reads the current line up to the cursor,
/// finds the trailing same-script token, selects exactly that token and
/// converts it. Stays on one line so it never touches previous lines.
fn handle_auto() -> Result<(), Box<dyn std::error::Error>> {
    dlog!("[auto] hotkey fired");
    wait_for_modifiers_release();

    let mut enigo = Enigo::new(&Settings::default())?;
    let mut clipboard = Clipboard::new()?;
    let previous = clipboard.get_text().ok();

    // 1) Select from the cursor back to the start of the CURRENT line and read
    //    it. Staying on one line means we never grab a previous line.
    select_to_line_start(&mut enigo);
    let line = copy_selection(&mut enigo, &mut clipboard);
    dlog!("[auto] line before cursor: {line:?}");

    // 2) Collapse the selection back to the caret (its right edge).
    let _ = enigo.key(Key::RightArrow, Direction::Click);
    thread::sleep(Duration::from_millis(30));

    // 3) Find the trailing token: same script, no whitespace crossing.
    let run = trailing_run(&line);
    dlog!("[auto] run to convert: {run:?}");
    let n = run.chars().count();
    if n == 0 {
        dlog!("[auto] no word directly before the cursor.");
        restore(&mut clipboard, previous);
        return Ok(());
    }

    // 4) Select exactly that token (Shift+Left n times) — no clipboard reads in
    //    the loop, so nothing to race.
    let _ = enigo.key(Key::Shift, Direction::Press);
    for _ in 0..n {
        let _ = enigo.key(Key::LeftArrow, Direction::Click);
    }
    let _ = enigo.key(Key::Shift, Direction::Release);
    thread::sleep(Duration::from_millis(30));

    // 5) Convert the token we already know and paste it over that selection.
    paste_converted(&mut enigo, &mut clipboard, &run, previous)
}

/// Shared tail: convert `selected`, paste it over the current selection, then
/// restore the previous clipboard.
fn paste_converted(
    enigo: &mut Enigo,
    clipboard: &mut Clipboard,
    selected: &str,
    previous: Option<String>,
) -> Result<(), Box<dyn std::error::Error>> {
    let converted = layout::convert(selected);
    dlog!("[convert] {selected:?} -> {converted:?}");
    if converted == selected {
        // Nothing on the keyboard map changed; leave everything alone.
        dlog!("[convert] no change; nothing pasted");
        restore(clipboard, previous);
        return Ok(());
    }

    clipboard.set_text(converted)?;
    thread::sleep(Duration::from_millis(60));
    send_ctrl_combo(enigo, 'v');

    // Word (and some other apps) read the clipboard a beat AFTER Ctrl+V. If we
    // restore the old clipboard too soon, the app ends up pasting the old text.
    thread::sleep(Duration::from_millis(400));

    restore(clipboard, previous);
    Ok(())
}

/// Which language a character belongs to for run detection.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Script {
    Thai,
    Latin,
}

/// Thai block -> Thai; whitespace -> None (neutral, doesn't break a run);
/// everything else -> Latin.
fn script_of(c: char) -> Option<Script> {
    if ('\u{0E00}'..='\u{0E7F}').contains(&c) {
        Some(Script::Thai)
    } else if c.is_whitespace() {
        None
    } else {
        Some(Script::Latin)
    }
}

/// Press Ctrl + <key> + release Ctrl.
fn send_ctrl_combo(enigo: &mut Enigo, key: char) {
    let _ = enigo.key(Key::Control, Direction::Press);
    let _ = enigo.key(Key::Unicode(key), Direction::Click);
    let _ = enigo.key(Key::Control, Direction::Release);
}

/// Select from the caret back to the start of the current line: Shift+Home.
fn select_to_line_start(enigo: &mut Enigo) {
    let _ = enigo.key(Key::Shift, Direction::Press);
    let _ = enigo.key(Key::Home, Direction::Click);
    let _ = enigo.key(Key::Shift, Direction::Release);
    thread::sleep(Duration::from_millis(20));
}

/// The trailing run of same-script, non-whitespace characters in `line`
/// (scanning from the end). E.g. "hello mflv[" -> "mflv[". Stops at a space or
/// at a change between Thai and Latin, so it never reaches across a word/line.
fn trailing_run(line: &str) -> String {
    let mut out: Vec<char> = Vec::new();
    let mut target: Option<Script> = None;
    for c in line.chars().rev() {
        match script_of(c) {
            None => break, // whitespace -> stop
            Some(s) => match target {
                None => {
                    target = Some(s);
                    out.push(c);
                }
                Some(t) if s == t => out.push(c),
                Some(_) => break, // script change -> stop
            },
        }
    }
    out.reverse();
    out.into_iter().collect()
}

/// Copy the current selection reliably. We first stamp the clipboard with a
/// sentinel, send Ctrl+C, then poll until the clipboard actually changes — so we
/// never read stale contents from a previous copy (the bug that made auto-mode
/// grab only one character). Returns "" if nothing was copied.
fn copy_selection(enigo: &mut Enigo, clipboard: &mut Clipboard) -> String {
    let sentinel = "\u{1}__thaikeyfix_sentinel__";
    let _ = clipboard.set_text(sentinel);
    thread::sleep(Duration::from_millis(20));
    send_ctrl_combo(enigo, 'c');
    for _ in 0..40 {
        thread::sleep(Duration::from_millis(20));
        if let Ok(t) = clipboard.get_text() {
            if t != sentinel {
                return t;
            }
        }
    }
    String::new()
}

/// Poll until Ctrl, Alt and both trigger keys (` and 1) are physically
/// released (up to ~1s), so simulated keystrokes don't collide with held keys.
fn wait_for_modifiers_release() {
    for _ in 0..100 {
        let down = |vk: i32| unsafe { GetAsyncKeyState(vk) } as u16 & 0x8000 != 0;
        if !down(VK_MENU) && !down(VK_CONTROL) && !down(VK_OEM_3) && !down(VK_1) {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn restore(clipboard: &mut Clipboard, previous: Option<String>) {
    if let Some(prev) = previous {
        let _ = clipboard.set_text(prev);
    }
}
