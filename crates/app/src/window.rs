//! The main window's place on screen: restored from `settings.json` before
//! it is shown, and followed while it runs so the restored size and
//! position can be saved even when it closes maximized.

use std::cell::Cell;
use std::rc::Rc;

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
use slint::{PhysicalPosition, PhysicalSize};

use crate::settings::Placement;
use crate::win32::{self, TitleColors};

/// Puts the window where it was. Called before it is shown: Slint then
/// creates the native window with these values, so it does not jump.
pub fn restore(window: &slint::Window, placement: Option<Placement>) {
    let Some(p) = placement else { return };
    if win32::title_bar_on_screen(p.x, p.y, p.width) {
        window.set_position(PhysicalPosition::new(p.x, p.y));
    } else {
        tracing::info!("the saved window position is off screen, using the default");
    }
    window.set_size(PhysicalSize::new(p.width, p.height));
    if p.maximized {
        window.set_maximized(true);
    }
}

/// The window's restored place, kept up to date by winit's events.
pub struct Tracker {
    normal: Cell<Option<Placement>>,
    marked: Cell<bool>,
    title: TitleColors,
}

impl Tracker {
    /// Follows the window; `start` is the place it was restored to. Slint
    /// keeps one winit hook per window and a later one replaces this one,
    /// so every other reader of the events goes in `also`. `title` paints
    /// the system title bar once the native window exists.
    pub fn install(
        window: &slint::Window,
        start: Option<Placement>,
        key: u64,
        title: TitleColors,
        mut also: impl FnMut(&winit::event::WindowEvent) + 'static,
    ) -> Rc<Tracker> {
        let tracker = Rc::new(Tracker {
            normal: Cell::new(start),
            marked: Cell::new(false),
            title,
        });
        let weak = Rc::downgrade(&tracker);
        window.on_winit_window_event(move |window, event| {
            if let Some(tracker) = weak.upgrade() {
                tracker.event(window, event, key);
            }
            also(event);
            EventResult::Propagate
        });
        tracker
    }

    fn event(&self, window: &slint::Window, event: &winit::event::WindowEvent, key: u64) {
        use winit::event::WindowEvent;
        let first = !self.marked.replace(true);
        if first {
            match hwnd(window) {
                Some(hwnd) => {
                    win32::mark_window(hwnd, key);
                    win32::paint_title_bar(hwnd, self.title);
                }
                None => tracing::warn!("no native handle of the main window"),
            }
        }
        // The window may never move or resize: then its first place counts,
        // and the place it has when the user closes it.
        let relevant = matches!(
            event,
            WindowEvent::Moved(_) | WindowEvent::Resized(_) | WindowEvent::CloseRequested
        );
        if !first && !relevant {
            return;
        }
        // Maximized and minimized places are not the ones to come back to.
        let current = window.with_winit_window(|w| {
            if w.is_maximized() || w.is_minimized() == Some(true) {
                return None;
            }
            let position = w.outer_position().ok()?;
            let size = w.inner_size();
            (size.width > 0 && size.height > 0).then_some(Placement {
                x: position.x,
                y: position.y,
                width: size.width,
                height: size.height,
                maximized: false,
            })
        });
        if let Some(Some(place)) = current {
            self.normal.set(Some(place));
        }
    }

    /// What to save: the restored place, and whether it is maximized now.
    pub fn placement(&self, window: &slint::Window) -> Option<Placement> {
        let mut place = self.normal.get()?;
        place.maximized = window.is_maximized();
        Some(place)
    }
}

fn hwnd(window: &slint::Window) -> Option<isize> {
    window
        .with_winit_window(|w| match w.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
            _ => None,
        })
        .flatten()
}
