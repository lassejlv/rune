//! Native macOS window tabbing queries and actions on [`WindowHandle`]
//! (`NSWindow.tabbingIdentifier`, `NSWindow.tabbingMode`, and `NSWindowTabGroup` operations).

use super::WindowHandle;

#[cfg(test)]
#[path = "tabbing_tests.rs"]
mod tests;

impl WindowHandle {
    /// Returns this window's live native macOS tabbing identifier (`NSWindow.tabbingIdentifier`).
    ///
    /// Returns `None` before native creation, after closing, for non-activating panels, off the UI
    /// thread, and on non-macOS, headless, or web runs. Call on the UI thread.
    pub fn tabbing_identifier(&self) -> Option<String> {
        #[cfg(target_os = "macos")]
        {
            let window = self.window().ok()?;
            crate::platform::macos::tabbing::tabbing_identifier(&window)
        }
        #[cfg(not(target_os = "macos"))]
        {
            None
        }
    }

    /// Returns this window's live native macOS tabbing mode (`NSWindow.tabbingMode`).
    ///
    /// Returns `None` before native creation, after closing, for non-activating panels, for
    /// unrecognized AppKit modes, off the UI thread, and on non-macOS, headless, or web runs. Call
    /// on the UI thread.
    pub fn tabbing_mode(&self) -> Option<crate::MacTabbingMode> {
        #[cfg(target_os = "macos")]
        {
            let window = self.window().ok()?;
            crate::platform::macos::tabbing::tabbing_mode(&window)
        }
        #[cfg(not(target_os = "macos"))]
        {
            None
        }
    }

    /// Adds `other` as a tab next to this window in its native macOS `NSWindowTabGroup`
    /// (`-[NSWindow addTabbedWindow:ordered:NSWindowAbove]`).
    ///
    /// Returns `true` when invoked on two distinct, live, titled, non-panel macOS windows whose
    /// `tabbingMode` is not [`MacTabbingMode::Disallowed`](crate::MacTabbingMode::Disallowed).
    /// Returns `false` as a no-op when either window is closed, both handles refer to the same
    /// window, either is a non-activating panel, borderless, or disallowed, off the UI thread, or
    /// on non-macOS, headless, and web runs. Call on the UI thread.
    ///
    /// ```no_run
    /// use rune::WindowHandle;
    ///
    /// fn group_tabs(primary: &WindowHandle, secondary: &WindowHandle) -> bool {
    ///     primary.add_tabbed_window(secondary)
    /// }
    /// ```
    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
    pub fn add_tabbed_window(&self, other: &WindowHandle) -> bool {
        #[cfg(target_os = "macos")]
        {
            let (Ok(host), Ok(tab)) = (self.window(), other.window()) else { return false };
            crate::platform::macos::tabbing::add_tabbed_window(&host, &tab)
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }

    /// Merges all open macOS windows sharing this window's `tabbingIdentifier` into a single
    /// native `NSWindowTabGroup` (`-[NSWindow mergeAllWindows:]`), matching `Window -> Merge All
    /// Windows`.
    ///
    /// Returns `true` when invoked on a live, titled, non-panel macOS window whose `tabbingMode`
    /// is not [`MacTabbingMode::Disallowed`](crate::MacTabbingMode::Disallowed); returns `false`
    /// otherwise and on non-macOS, headless, or web runs. Call on the UI thread.
    pub fn merge_all_windows(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            let Ok(window) = self.window() else { return false };
            crate::platform::macos::tabbing::merge_all_windows(&window)
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }

    /// Shows or hides this window's native macOS tab bar (`-[NSWindow toggleTabBar:]`).
    ///
    /// Returns `true` when invoked on a live, titled, non-panel macOS window whose `tabbingMode`
    /// is not [`MacTabbingMode::Disallowed`](crate::MacTabbingMode::Disallowed); returns `false`
    /// otherwise and on non-macOS, headless, or web runs. Call on the UI thread.
    pub fn toggle_tab_bar(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            let Ok(window) = self.window() else { return false };
            crate::platform::macos::tabbing::toggle_tab_bar(&window)
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }

    /// Selects the next tab of this window's native macOS tab group, wrapping around
    /// (`-[NSWindow selectNextTab:]`, `Window -> Show Next Tab`).
    ///
    /// Returns `true` when invoked on a live, titled, non-panel macOS window whose `tabbingMode`
    /// is not [`MacTabbingMode::Disallowed`](crate::MacTabbingMode::Disallowed); returns `false`
    /// otherwise and on non-macOS, headless, or web runs. Call on the UI thread.
    pub fn select_next_tab(&self) -> bool {
        self.step_tab(true)
    }

    /// Selects the previous tab of this window's native macOS tab group, wrapping around
    /// (`-[NSWindow selectPreviousTab:]`, `Window -> Show Previous Tab`). Returns as
    /// [`Self::select_next_tab`] does.
    pub fn select_previous_tab(&self) -> bool {
        self.step_tab(false)
    }

    /// Makes this window the selected tab of its native macOS tab group without activating the
    /// app or taking the keyboard (`NSWindowTabGroup.selectedWindow`), as clicking its tab in a
    /// background window would. Returns as [`Self::select_next_tab`] does.
    pub fn select_tab(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            let Ok(window) = self.window() else { return false };
            crate::platform::macos::tabbing::select_in_group(&window)
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }

    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
    fn step_tab(&self, next: bool) -> bool {
        #[cfg(target_os = "macos")]
        {
            let Ok(window) = self.window() else { return false };
            crate::platform::macos::tabbing::select_tab(&window, next)
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }

    /// Runs `handler` on the UI thread when the new-tab button (`+`) in this window's native
    /// macOS tab bar is pressed (`-newWindowForTab:`); AppKit shows the button once a handler is
    /// set. The handler lives as long as the window; setting another replaces it. Typically it
    /// opens a window and adds it with [`Self::add_tabbed_window`].
    ///
    /// Returns `true` when set on a live, non-panel macOS window; returns `false` before native
    /// creation, after closing, off the UI thread, and on non-macOS, headless, or web runs.
    ///
    /// ```no_run
    /// use rune::WindowHandle;
    ///
    /// fn plus_opens_a_tab(window: &WindowHandle) -> bool {
    ///     window.on_new_tab(|| println!("open a tab"))
    /// }
    /// ```
    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
    pub fn on_new_tab(&self, handler: impl Fn() + 'static) -> bool {
        #[cfg(target_os = "macos")]
        {
            let Ok(window) = self.window() else { return false };
            crate::platform::macos::tabbing::on_new_tab(&window, std::rc::Rc::new(handler))
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }

    /// Keeps this window's native macOS tab bar in its titlebar row, beside the traffic lights,
    /// instead of AppKit's separate row below it, until the window closes. With `tint`, the
    /// bar's track is left clear over the window's background and the selected tab's glass is
    /// tinted toward it (AppKit's own glass otherwise). Calling again replaces the tint. AppKit
    /// keeps one bar on the group's selected window and rebuilds it as tabs come and go; Rune puts
    /// it back on each window update. `shown` hears whether the window shows a tab bar, at once
    /// and whenever that changes (a second tab, the last but one closing), so the window can
    /// give its titlebar row to the tabs. Use with a full-size content view and a transparent
    /// titlebar, the window drawing its own titlebar background.
    ///
    /// Returns `true` when set on a live, non-panel macOS window; returns `false` before native
    /// creation, after closing, off the UI thread, and on non-macOS, headless, or web runs.
    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
    pub fn tabs_in_titlebar(&self, tint: Option<crate::Color>, shown: impl Fn(bool) + 'static) -> bool {
        #[cfg(target_os = "macos")]
        {
            let Ok(window) = self.window() else { return false };
            let srgb = tint.map(|c| {
                [crate::color::srgb_encode(c.r), crate::color::srgb_encode(c.g), crate::color::srgb_encode(c.b), c.a]
            });
            crate::platform::macos::tabbing::tabs_in_titlebar(&window, srgb, std::rc::Rc::new(shown))
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }

    /// Selects tab `index` (from 0) of this window's native macOS tab group, or the last tab for
    /// `None` or an index past the end, giving it the keyboard while the app is active
    /// (`NSWindowTabGroup.selectedWindow`). Returns `false` outside a tab group and as
    /// [`Self::select_next_tab`] does.
    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
    pub fn select_tab_at(&self, index: Option<usize>) -> bool {
        #[cfg(target_os = "macos")]
        {
            let Ok(window) = self.window() else { return false };
            crate::platform::macos::tabbing::select_tab_at(&window, index)
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }

    /// Moves this window's tab `by` places along its native macOS tab group, clamped to the
    /// ends, keeping it selected (`-[NSWindowTabGroup insertWindow:atIndex:]`). Returns `false`
    /// when it doesn't move and as [`Self::select_next_tab`] does.
    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
    pub fn move_tab(&self, by: isize) -> bool {
        #[cfg(target_os = "macos")]
        {
            let Ok(window) = self.window() else { return false };
            crate::platform::macos::tabbing::move_tab(&window, by)
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }
}
