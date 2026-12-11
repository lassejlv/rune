//! macOS Dock icon badge and progress state machines and the single `NSDockTile` writer.
//!
//! Both per-window counts ([`crate::WindowHandle::set_taskbar`]) and the app-wide override
//! ([`crate::taskbar::set_app_badge`]) flow through [`DockBadgeState`] so opening, updating, or
//! closing a window can never overwrite an active app-wide override, and clearing the override
//! restores the live per-window saturating aggregate immediately.

use std::collections::HashMap;

use crate::taskbar::TaskbarProgress;

/// Formats a resolved Dock badge count for `NSDockTile.badgeLabel`:
/// `None` clears the badge (`0`), and `Some(n.to_string())` displays `n`.
pub(crate) fn badge_label_for(count: u32) -> Option<String> {
    (count > 0).then(|| count.to_string())
}

/// Pure badge-resolution state machine backing macOS's single Dock badge writer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct DockBadgeState {
    /// Non-zero per-window counts keyed by `u64::from(WindowId)`.
    windows: HashMap<u64, u32>,
    /// Optional app-wide override (`Some(0)` hides; `Some(n)` shows `n`; `None` uses aggregate).
    app_override: Option<u32>,
}

impl DockBadgeState {
    /// Saturating sum of all live per-window counts.
    pub(crate) fn window_aggregate(&self) -> u32 {
        self.windows
            .values()
            .copied()
            .fold(0u32, u32::saturating_add)
    }

    /// Effective count currently owned by the Dock icon.
    pub(crate) fn effective_count(&self) -> u32 {
        self.app_override.unwrap_or_else(|| self.window_aggregate())
    }

    /// Active app-wide override, if any.
    #[cfg(test)]
    pub(crate) fn app_override(&self) -> Option<u32> {
        self.app_override
    }

    /// Sets or clears (`0`) a window's badge contribution.
    ///
    /// Returns `Some(effective_count)` when no app-wide override is active so the writer updates
    /// `NSDockTile`, or `None` when an app-wide override owns the Dock badge and must not be
    /// overwritten.
    pub(crate) fn set_window_count(&mut self, window_id: u64, count: u32) -> Option<u32> {
        if count == 0 {
            self.windows.remove(&window_id);
        } else {
            self.windows.insert(window_id, count);
        }
        if self.app_override.is_some() {
            None
        } else {
            Some(self.window_aggregate())
        }
    }

    /// Removes a closed or released window's badge contribution.
    ///
    /// Returns `Some(effective_count)` only when removing the window changes the live Dock badge
    /// (the window had a non-zero count, no app-wide override is active, and the aggregate
    /// changed). Returns `None` otherwise so closing windows while overridden — including the
    /// last window — never disturbs the app-wide badge.
    pub(crate) fn remove_window(&mut self, window_id: u64) -> Option<u32> {
        let before = self.effective_count();
        self.windows.remove(&window_id)?;
        let after = self.effective_count();
        (after != before).then_some(after)
    }

    /// Sets (`Some(count)`) or clears (`None`) the app-wide override and returns the count the
    /// Dock tile must display immediately.
    pub(crate) fn set_app_override(&mut self, count: Option<u32>) -> u32 {
        self.app_override = count;
        self.effective_count()
    }
}

/// Which progress the Dock icon shows: the most pressing of the app's windows'.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct DockProgressState {
    /// Windows with a bar, keyed by `u64::from(WindowId)`.
    windows: HashMap<u64, TaskbarProgress>,
}

impl DockProgressState {
    /// The bar the Dock icon shows: the highest-priority one, the larger percent between
    /// windows that both show one.
    pub(crate) fn effective(&self) -> TaskbarProgress {
        self.windows
            .values()
            .copied()
            .max_by_key(|p| match p {
                TaskbarProgress::Normal(percent) => (p.priority(), *percent),
                _ => (p.priority(), 0),
            })
            .unwrap_or_default()
    }

    /// Sets (`None` clears) a window's bar. Returns the Dock's bar when it changed.
    pub(crate) fn set_window(&mut self, window_id: u64, progress: TaskbarProgress) -> Option<TaskbarProgress> {
        let before = self.effective();
        if progress == TaskbarProgress::None {
            self.windows.remove(&window_id);
        } else {
            self.windows.insert(window_id, progress);
        }
        let after = self.effective();
        (after != before).then_some(after)
    }
}

#[cfg(target_os = "macos")]
mod runtime {
    use super::{DockBadgeState, DockProgressState, badge_label_for};
    use crate::taskbar::TaskbarProgress;
    use objc2::rc::Retained;
    use objc2_app_kit::{NSImageView, NSProgressIndicator, NSProgressIndicatorStyle, NSView};
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    use crate::taskbar::AppBadgeError;
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;
    use objc2_foundation::NSString;
    use std::cell::RefCell;

    thread_local! {
        /// Main-thread state for Rune's single macOS Dock badge writer.
        static STATE: RefCell<DockBadgeState> = RefCell::new(DockBadgeState::default());
        /// Main-thread state for the Dock icon's progress bar.
        static PROGRESS: RefCell<DockProgressState> = RefCell::new(DockProgressState::default());
        /// The tile's content while a bar shows: the app icon with the bar over it, kept so a
        /// new value only moves the bar.
        static TILE: RefCell<Option<(Retained<NSImageView>, Retained<NSProgressIndicator>)>> =
            const { RefCell::new(None) };
    }

    /// Draws `progress` across the bottom of the Dock icon, or puts the plain icon back.
    fn write_progress(app: &NSApplication, mtm: MainThreadMarker, progress: TaskbarProgress) {
        let tile = app.dockTile();
        if progress == TaskbarProgress::None {
            tile.setContentView(None);
            tile.display();
            TILE.with_borrow_mut(|views| *views = None);
            return;
        }
        let (value, indeterminate) = match progress {
            TaskbarProgress::Normal(percent) => (f64::from(percent.min(100)), false),
            TaskbarProgress::Busy => (0.0, true),
            TaskbarProgress::Paused | TaskbarProgress::Error | TaskbarProgress::None => (100.0, false),
        };
        TILE.with_borrow_mut(|views| {
            let (icon, bar) = views.get_or_insert_with(|| {
                let size = tile.size();
                let icon = NSImageView::initWithFrame(mtm.alloc(), NSRect::new(NSPoint::new(0.0, 0.0), size));
                icon.setImage(app.applicationIconImage().as_deref());
                let inset = size.width * 0.12;
                let frame = NSRect::new(NSPoint::new(inset, size.height * 0.06), NSSize::new(size.width - 2.0 * inset, 20.0));
                let bar = NSProgressIndicator::initWithFrame(mtm.alloc(), frame);
                bar.setStyle(NSProgressIndicatorStyle::Bar);
                bar.setMinValue(0.0);
                bar.setMaxValue(100.0);
                icon.addSubview(&bar);
                (icon, bar)
            });
            bar.setIndeterminate(indeterminate);
            bar.setDoubleValue(value);
            let view: &NSView = icon;
            tile.setContentView(Some(view));
        });
        tile.display();
    }

    pub(super) fn set_window_progress(window_id: u64, progress: TaskbarProgress) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let next = PROGRESS.with_borrow_mut(|state| state.set_window(window_id, progress));
        if let Some(effective) = next
            && let Some(app) = crate::platform::macos::appearance::existing_shared_app(mtm)
        {
            write_progress(&app, mtm, effective);
        }
    }

    fn write_dock_tile(app: &NSApplication, count: u32) {
        let tile = app.dockTile();
        let label = badge_label_for(count).map(|text| NSString::from_str(&text));
        tile.setBadgeLabel(label.as_deref());
    }

    pub(super) fn set_window_count(window_id: u64, count: u32) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let next = STATE.with_borrow_mut(|state| state.set_window_count(window_id, count));
        if let Some(effective) = next
            && let Some(app) = crate::platform::macos::appearance::existing_shared_app(mtm)
        {
            write_dock_tile(&app, effective);
        }
    }

    pub(super) fn remove_window(window_id: u64) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        set_window_progress(window_id, TaskbarProgress::None);
        let next = STATE.with_borrow_mut(|state| state.remove_window(window_id));
        if let Some(effective) = next
            && let Some(app) = crate::platform::macos::appearance::existing_shared_app(mtm)
        {
            write_dock_tile(&app, effective);
        }
    }

    pub(super) fn set_app_badge(count: Option<u32>) -> Result<(), AppBadgeError> {
        let Some(mtm) = MainThreadMarker::new() else {
            return Err(AppBadgeError::NotMainThread);
        };
        let Some(app) = crate::platform::macos::appearance::existing_shared_app(mtm) else {
            return Err(AppBadgeError::NoApplication);
        };
        let effective = STATE.with_borrow_mut(|state| state.set_app_override(count));
        write_dock_tile(&app, effective);
        Ok(())
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn set_window_count(window_id: u64, count: u32) {
    runtime::set_window_count(window_id, count);
}

#[cfg(target_os = "macos")]
pub(crate) fn set_window_progress(window_id: u64, progress: crate::taskbar::TaskbarProgress) {
    runtime::set_window_progress(window_id, progress);
}

#[cfg(target_os = "macos")]
pub(crate) fn remove_window(window_id: u64) {
    runtime::remove_window(window_id);
}

#[cfg(target_os = "macos")]
pub(crate) fn set_app_badge(count: Option<u32>) -> Result<(), crate::taskbar::AppBadgeError> {
    runtime::set_app_badge(count)
}

#[cfg(test)]
#[path = "macos_tests.rs"]
mod tests;
