//! The few Windows calls Slint and winit do not cover: one window per data
//! folder, and whether a saved position is still on a monitor.
#![allow(unsafe_code)] // FFI calls into user32 and kernel32, each commented.

use std::path::Path;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, RECT,
};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromRect};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetPropW, IsIconic, SW_RESTORE, SetForegroundWindow, SetPropW, ShowWindow,
};
use windows_sys::core::BOOL;

/// Window property that marks the main window and names its data folder.
const MARK: &str = "DevNotes.Instance";

/// How long a second start waits for the first window to appear, when the
/// first program is itself still starting.
const FIND_FOR: Duration = Duration::from_secs(3);

/// Identifies one data folder, so a development copy with
/// `DEVNOTES_DATA_DIR` runs beside the installed one. FNV-1a over the
/// lower-cased path: Windows paths ignore case.
pub fn instance_key(data: &Path) -> u64 {
    let path = data.to_string_lossy().to_lowercase();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in path.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    // A property value of 0 reads as "no property".
    hash | 1
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The first window of this data folder holds a named mutex until the
/// process ends. Returns false when another process already holds it.
pub fn claim_instance(key: u64) -> bool {
    let name = wide(&format!("Local\\DevNotes-{key:016x}"));
    // SAFETY: `name` is a NUL-terminated UTF-16 string that outlives the
    // call; null security attributes mean the defaults. The handle is
    // deliberately never closed: Windows releases it when the process ends.
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    // SAFETY: no arguments; reads this thread's last error, set by the call above.
    let error = unsafe { GetLastError() };
    if handle.is_null() {
        tracing::warn!(error, "could not create the single-instance mutex");
        // Better two windows than none.
        return true;
    }
    error != ERROR_ALREADY_EXISTS
}

/// Marks the main window so a second start finds it.
pub fn mark_window(hwnd: isize, key: u64) {
    let name = wide(MARK);
    // SAFETY: `hwnd` is the live main window of this thread; `name` is
    // NUL-terminated. The value is a number, not a handle anyone frees.
    let ok = unsafe { SetPropW(hwnd as HWND, name.as_ptr(), key as usize as HANDLE) };
    if ok == 0 {
        tracing::warn!("could not mark the main window");
    }
}

/// Colors of the system title bar, taken from the theme.
#[derive(Debug, Clone, Copy)]
pub struct TitleColors {
    pub caption: slint::Color,
    pub text: slint::Color,
    pub border: slint::Color,
}

/// Paints the system title bar and border in the window's own colors.
/// Windows 11 only; older versions ignore the attributes and keep the dark
/// title bar winit already asked for.
pub fn paint_title_bar(hwnd: isize, colors: TitleColors) {
    // COLORREF is 0x00BBGGRR.
    let colorref = |c: slint::Color| {
        u32::from(c.red()) | u32::from(c.green()) << 8 | u32::from(c.blue()) << 16
    };
    for (attribute, color) in [
        (DWMWA_CAPTION_COLOR, colors.caption),
        (DWMWA_TEXT_COLOR, colors.text),
        (DWMWA_BORDER_COLOR, colors.border),
    ] {
        let value = colorref(color);
        // SAFETY: `hwnd` is the live main window; `value` is a COLORREF on
        // the stack and the size passed is its size.
        let result = unsafe {
            DwmSetWindowAttribute(
                hwnd as HWND,
                attribute as u32,
                (&value as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
            )
        };
        if result != 0 {
            tracing::debug!(attribute, result, "title bar color not applied");
        }
    }
}

/// Brings the window of the first start to the front: restores it if
/// minimized and focuses it. Called by a second start before it exits.
pub fn focus_other(key: u64) -> bool {
    let started = Instant::now();
    loop {
        if let Some(hwnd) = find_marked(key) {
            // SAFETY: `hwnd` came from EnumWindows just now; if the window
            // closed since, these calls fail harmlessly.
            unsafe {
                if IsIconic(hwnd) != 0 {
                    ShowWindow(hwnd, SW_RESTORE);
                }
                // A process the user just started may take the foreground.
                SetForegroundWindow(hwnd);
            }
            return true;
        }
        if started.elapsed() >= FIND_FOR {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

struct Search {
    name: Vec<u16>,
    key: u64,
    found: Option<HWND>,
}

fn find_marked(key: u64) -> Option<HWND> {
    let mut search = Search {
        name: wide(MARK),
        key,
        found: None,
    };
    // SAFETY: the callback runs synchronously inside EnumWindows and gets a
    // pointer to `search`, which lives on this stack frame until it returns.
    unsafe { EnumWindows(Some(check_window), &mut search as *mut Search as LPARAM) };
    search.found
}

unsafe extern "system" fn check_window(hwnd: HWND, param: LPARAM) -> BOOL {
    // SAFETY: `param` is the `&mut Search` that `find_marked` passed.
    let search = unsafe { &mut *(param as *mut Search) };
    // SAFETY: `hwnd` is a top-level window EnumWindows gave; the name is
    // NUL-terminated.
    let value = unsafe { GetPropW(hwnd, search.name.as_ptr()) };
    if value as usize as u64 == search.key {
        search.found = Some(hwnd);
        return 0; // stop
    }
    1
}

/// Whether the top strip of a window at this place, where the title bar
/// is, lies on a monitor. False after the monitor it was on is gone.
pub fn title_bar_on_screen(x: i32, y: i32, width: u32) -> bool {
    let width = i32::try_from(width).unwrap_or(i32::MAX);
    let strip = RECT {
        left: x,
        top: y,
        right: x.saturating_add(width),
        bottom: y.saturating_add(32),
    };
    // SAFETY: `strip` is a valid RECT on the stack for the call.
    let monitor = unsafe { MonitorFromRect(&strip, MONITOR_DEFAULTTONULL) };
    !monitor.is_null()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_folders_get_their_own_key() {
        let installed = instance_key(Path::new(r"C:\Users\a\AppData\Roaming\DevNotes"));
        assert_eq!(
            installed,
            instance_key(Path::new(r"c:\users\A\appdata\roaming\devnotes"))
        );
        assert_ne!(
            installed,
            instance_key(Path::new(r"D:\DevNotesDesktop\.devdata"))
        );
        assert_eq!(installed & 1, 1);
    }

    #[test]
    fn only_the_first_claim_of_a_folder_wins() {
        let key = instance_key(Path::new(r"Z:\test\only_the_first_claim_wins"));
        assert!(claim_instance(key));
        assert!(!claim_instance(key));
    }

    #[test]
    fn a_place_far_off_every_monitor_is_not_on_screen() {
        assert!(!title_bar_on_screen(-1_000_000, -1_000_000, 1200));
    }
}
