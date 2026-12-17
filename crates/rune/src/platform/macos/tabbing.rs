//! AppKit native window tabbing (`NSWindow.tabbingIdentifier`, `NSWindow.tabbingMode`,
//! `NSWindowTabGroup` actions: `addTabbedWindow:ordered:`, `mergeAllWindows:`, `toggleTabBar:`,
//! `selectNextTab:`, `selectPreviousTab:`, and the tab bar's new-tab button, `newWindowForTab:`).

use std::cell::RefCell;
use std::ffi::{c_char, c_void};
use std::rc::Rc;

use objc2::MainThreadMarker;
use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyClass, AnyObject, Bool, ProtocolObject, Sel};
use objc2::{Message, sel};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSColor, NSView, NSWindow, NSWindowDidUpdateNotification, NSWindowOrderingMode,
    NSWindowStyleMask, NSWindowTabbingMode,
};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSObjectProtocol, NSString};

use crate::MacTabbingMode;
use crate::window::spec::{TabbingEligibility, can_add_tabbed_window};

#[cfg(test)]
#[path = "tabbing_tests.rs"]
mod tests;

const _: () = {
    assert!(NSWindowTabbingMode::Automatic.0 == MacTabbingMode::Automatic.to_raw());
    assert!(NSWindowTabbingMode::Preferred.0 == MacTabbingMode::Preferred.to_raw());
    assert!(NSWindowTabbingMode::Disallowed.0 == MacTabbingMode::Disallowed.to_raw());
};

/// Maps Rune's [`MacTabbingMode`] onto AppKit's `NSWindowTabbingMode`.
pub(super) const fn to_ns_tabbing_mode(mode: MacTabbingMode) -> NSWindowTabbingMode {
    match mode {
        MacTabbingMode::Automatic => NSWindowTabbingMode::Automatic,
        MacTabbingMode::Preferred => NSWindowTabbingMode::Preferred,
        MacTabbingMode::Disallowed => NSWindowTabbingMode::Disallowed,
    }
}

/// Maps AppKit's `NSWindowTabbingMode` back to [`MacTabbingMode`].
pub(super) const fn from_ns_tabbing_mode(mode: NSWindowTabbingMode) -> Option<MacTabbingMode> {
    MacTabbingMode::from_raw(mode.0)
}

/// Small seam over `NSWindow` so unit tests verify tabbing option application, mode mapping, and
/// action guards without requiring a live WindowServer connection on the main thread.
pub(super) trait TabbingTarget {
    fn is_panel(&self) -> bool;
    fn is_titled(&self) -> bool;
    fn tabbing_mode(&self) -> NSWindowTabbingMode;
    fn set_tabbing_mode(&self, mode: NSWindowTabbingMode);
    fn tabbing_identifier(&self) -> String;
    fn set_tabbing_identifier(&self, identifier: &NSString);
    fn add_tabbed_window_above(&self, other: &Self);
    fn merge_all_windows(&self);
    fn toggle_tab_bar(&self);
    fn select_next_tab(&self);
    fn select_previous_tab(&self);
    fn select_in_group(&self);
}

impl TabbingTarget for NSWindow {
    fn is_panel(&self) -> bool {
        super::is_panel_object(self)
    }

    fn is_titled(&self) -> bool {
        self.styleMask().contains(NSWindowStyleMask::Titled)
    }

    fn tabbing_mode(&self) -> NSWindowTabbingMode {
        self.tabbingMode()
    }

    fn set_tabbing_mode(&self, mode: NSWindowTabbingMode) {
        self.setTabbingMode(mode);
    }

    fn tabbing_identifier(&self) -> String {
        self.tabbingIdentifier().to_string()
    }

    fn set_tabbing_identifier(&self, identifier: &NSString) {
        self.setTabbingIdentifier(identifier);
    }

    fn add_tabbed_window_above(&self, other: &Self) {
        self.addTabbedWindow_ordered(other, NSWindowOrderingMode::Above);
    }

    fn merge_all_windows(&self) {
        self.mergeAllWindows(None);
    }

    fn toggle_tab_bar(&self) {
        self.toggleTabBar(None);
    }

    fn select_next_tab(&self) {
        self.selectNextTab(None);
    }

    fn select_previous_tab(&self) {
        self.selectPreviousTab(None);
    }

    fn select_in_group(&self) {
        if let Some(group) = self.tabGroup() {
            group.setSelectedWindow(Some(self));
        }
    }
}

fn eligibility(target: &impl TabbingTarget) -> TabbingEligibility {
    TabbingEligibility {
        is_panel: target.is_panel(),
        is_titled: target.is_titled(),
        mode: from_ns_tabbing_mode(target.tabbing_mode()),
    }
}

pub(super) fn apply_options_to(
    target: &impl TabbingTarget,
    identifier: Option<&str>,
    mode: Option<MacTabbingMode>,
) {
    if target.is_panel() {
        return;
    }
    if let Some(id) = identifier {
        target.set_tabbing_identifier(&NSString::from_str(id));
    }
    if let Some(mode) = mode {
        target.set_tabbing_mode(to_ns_tabbing_mode(mode));
    }
}

pub(super) fn read_identifier_from(target: &impl TabbingTarget) -> Option<String> {
    if target.is_panel() {
        return None;
    }
    Some(target.tabbing_identifier())
}

pub(super) fn read_mode_from(target: &impl TabbingTarget) -> Option<MacTabbingMode> {
    if target.is_panel() {
        return None;
    }
    from_ns_tabbing_mode(target.tabbing_mode())
}

pub(super) fn add_tabbed_window_to<T: TabbingTarget>(
    host: &T,
    other: &T,
    same_window: bool,
) -> bool {
    if !can_add_tabbed_window(same_window, eligibility(host), eligibility(other)) {
        return false;
    }
    host.add_tabbed_window_above(other);
    true
}

pub(super) fn merge_all_windows_on(target: &impl TabbingTarget) -> bool {
    if !eligibility(target).allows_action() {
        return false;
    }
    target.merge_all_windows();
    true
}

pub(super) fn toggle_tab_bar_on(target: &impl TabbingTarget) -> bool {
    if !eligibility(target).allows_action() {
        return false;
    }
    target.toggle_tab_bar();
    true
}

pub(super) fn select_in_group_on(target: &impl TabbingTarget) -> bool {
    if !eligibility(target).allows_action() {
        return false;
    }
    target.select_in_group();
    true
}

pub(super) fn select_tab_on(target: &impl TabbingTarget, next: bool) -> bool {
    if !eligibility(target).allows_action() {
        return false;
    }
    if next {
        target.select_next_tab();
    } else {
        target.select_previous_tab();
    }
    true
}

/// Applies configured `tabbingIdentifier` and `tabbingMode` to an ordinary macOS `NSWindow`.
/// Adopted `NSPanel`s are ignored.
pub(crate) fn apply_options(window: &NSWindow, options: &crate::MacWindowOptions) {
    apply_options_to(window, options.tabbing_identifier.as_deref(), options.tabbing_mode);
}

/// Reads `NSWindow.tabbingIdentifier` on the main thread for an ordinary macOS window.
pub(crate) fn tabbing_identifier(window: &winit::window::Window) -> Option<String> {
    let _mtm = MainThreadMarker::new()?;
    let ns = super::ns_window(window)?;
    read_identifier_from(&*ns)
}

/// Reads `NSWindow.tabbingMode` on the main thread for an ordinary macOS window.
pub(crate) fn tabbing_mode(window: &winit::window::Window) -> Option<MacTabbingMode> {
    let _mtm = MainThreadMarker::new()?;
    let ns = super::ns_window(window)?;
    read_mode_from(&*ns)
}

/// Adds `other` as a native macOS tab above `host` (`-[NSWindow addTabbedWindow:ordered:]`).
pub(crate) fn add_tabbed_window(
    host: &winit::window::Window,
    other: &winit::window::Window,
) -> bool {
    let Some(_mtm) = MainThreadMarker::new() else { return false };
    let (Some(host_ns), Some(other_ns)) = (super::ns_window(host), super::ns_window(other)) else {
        return false;
    };
    let same = std::ptr::eq(Retained::as_ptr(&host_ns), Retained::as_ptr(&other_ns));
    add_tabbed_window_to(&*host_ns, &*other_ns, same)
}

/// Merges all open windows sharing `window`'s `tabbingIdentifier` into one tab group
/// (`-[NSWindow mergeAllWindows:]`).
pub(crate) fn merge_all_windows(window: &winit::window::Window) -> bool {
    let Some(_mtm) = MainThreadMarker::new() else { return false };
    let Some(ns) = super::ns_window(window) else { return false };
    merge_all_windows_on(&*ns)
}

/// Shows or hides the native macOS tab bar for `window` (`-[NSWindow toggleTabBar:]`).
pub(crate) fn toggle_tab_bar(window: &winit::window::Window) -> bool {
    let Some(_mtm) = MainThreadMarker::new() else { return false };
    let Some(ns) = super::ns_window(window) else { return false };
    toggle_tab_bar_on(&*ns)
}

/// Selects the next (or with `next` false, the previous) tab of `window`'s native tab group,
/// wrapping around (`-[NSWindow selectNextTab:]`, `-[NSWindow selectPreviousTab:]`).
pub(crate) fn select_tab(window: &winit::window::Window, next: bool) -> bool {
    let Some(_mtm) = MainThreadMarker::new() else { return false };
    let Some(ns) = super::ns_window(window) else { return false };
    select_tab_on(&*ns, next)
}

/// Makes `window` the selected tab of its native tab group without activating the app or
/// making it key (`NSWindowTabGroup.selectedWindow`).
pub(crate) fn select_in_group(window: &winit::window::Window) -> bool {
    let Some(_mtm) = MainThreadMarker::new() else { return false };
    let Some(ns) = super::ns_window(window) else { return false };
    select_in_group_on(&*ns)
}

/// Selects tab `index` of `window`'s native tab group (the last one for `None` or past the end),
/// giving it the keyboard while the app is active, as clicking its tab does.
pub(crate) fn select_tab_at(window: &winit::window::Window, index: Option<usize>) -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    let Some(ns) = super::ns_window(window) else { return false };
    let (Some(group), Some(tabs)) = (ns.tabGroup(), ns.tabbedWindows()) else { return false };
    let count = tabs.count();
    if count == 0 {
        return false;
    }
    let target = tabs.objectAtIndex(index.map_or(count - 1, |i| i.min(count - 1)));
    if objc2_app_kit::NSApplication::sharedApplication(mtm).isActive() {
        target.makeKeyAndOrderFront(None);
    } else {
        group.setSelectedWindow(Some(&target));
    }
    true
}

/// Moves `window`'s tab `by` places along its native tab group, clamped to the ends, keeping it
/// selected.
pub(crate) fn move_tab(window: &winit::window::Window, by: isize) -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    let Some(ns) = super::ns_window(window) else { return false };
    let (Some(group), Some(tabs)) = (ns.tabGroup(), ns.tabbedWindows()) else { return false };
    let count = tabs.count() as isize;
    let Some(from) = (0..tabs.count()).find(|&i| std::ptr::eq(Retained::as_ptr(&tabs.objectAtIndex(i)), Retained::as_ptr(&ns))) else {
        return false;
    };
    let to = (from as isize + by).clamp(0, count - 1);
    if to == from as isize {
        return false;
    }
    group.removeWindow(&ns);
    group.insertWindow_atIndex(&ns, to);
    if objc2_app_kit::NSApplication::sharedApplication(mtm).isActive() {
        ns.makeKeyAndOrderFront(None);
    } else {
        group.setSelectedWindow(Some(&ns));
    }
    true
}

type NewTab = Rc<dyn Fn()>;

thread_local! {
    /// Each window's new-tab handler, for as long as the window lives.
    static NEW_TAB: RefCell<Vec<(Weak<NSWindow>, NewTab)>> = const { RefCell::new(Vec::new()) };
}

#[allow(unsafe_code)]
unsafe extern "C" {
    fn class_addMethod(class: *const AnyClass, selector: Sel, implementation: *const c_void, types: *const c_char) -> Bool;
}

/// `-newWindowForTab:`, which the tab bar's new-tab button sends: runs the window's handler.
/// A panic or a thread already tearing down does nothing.
extern "C" fn new_window_for_tab(window: *mut AnyObject, _: Sel, _: *mut AnyObject) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let handler = NEW_TAB
            .try_with(|slot| {
                slot.try_borrow().ok().and_then(|handlers| {
                    handlers
                        .iter()
                        .find(|(w, _)| w.load().is_some_and(|w| std::ptr::eq(Retained::as_ptr(&w).cast(), window)))
                        .map(|(_, f)| f.clone())
                })
            })
            .ok()
            .flatten();
        if let Some(handler) = handler {
            handler();
        }
    }));
}

/// Runs `handler` when the new-tab button in `window`'s native tab bar is pressed. AppKit shows
/// the button for windows of the class that answers `newWindowForTab:`, which this adds to it.
#[allow(unsafe_code)]
pub(crate) fn on_new_tab(window: &winit::window::Window, handler: NewTab) -> bool {
    let Some(_mtm) = MainThreadMarker::new() else { return false };
    let Some(ns) = super::ns_window(window) else { return false };
    if ns.is_panel() {
        return false;
    }
    let class = AnyObject::class(&ns);
    // SAFETY: on the main thread, adding a `v@:@` method to the window's class; a class that
    // already has it keeps it.
    unsafe {
        class_addMethod(class, sel!(newWindowForTab:), new_window_for_tab as *const c_void, c"v@:@".as_ptr());
    }
    NEW_TAB.with(|slot| {
        let mut handlers = slot.borrow_mut();
        handlers.retain(|(w, _)| w.load().is_some_and(|w| !std::ptr::eq(Retained::as_ptr(&w), Retained::as_ptr(&ns))));
        handlers.push((Weak::from_retained(&ns), handler));
    });
    true
}

/// A window whose native tab bar sits in its titlebar row, and the observer that keeps it there.
struct InlineTabs {
    window: Weak<NSWindow>,
    observer: Retained<ProtocolObject<dyn NSObjectProtocol>>,
}

thread_local! {
    static INLINE_TABS: RefCell<Vec<InlineTabs>> = const { RefCell::new(Vec::new()) };
}

/// The views under `view` whose class is `name`, depth first. AppKit's Swift classes carry a
/// mangled Objective-C name ending in theirs.
fn views_named(view: &NSView, name: &str, out: &mut Vec<Retained<NSView>>) {
    if view.class().name().to_bytes().ends_with(name.as_bytes()) {
        out.push(view.retain());
    }
    for child in view.subviews().iter() {
        views_named(&child, name, out);
    }
}

fn first_named(view: &NSView, name: &str) -> Option<Retained<NSView>> {
    let mut found = Vec::new();
    views_named(view, name, &mut found);
    found.into_iter().next()
}

/// Moves `window`'s tab bar, while it shows one, from AppKit's row below the titlebar into the
/// titlebar beside the traffic lights, hiding the emptied row; tints the tabs with `tint` (the
/// selected tab's glass, the bar's track left clear over the window's background). AppKit keeps
/// the one bar on the group's selected window and rebuilds it as tabs come and go, so this runs
/// again on each window update and does nothing once the bar is in place. Returns whether the
/// window shows a tab bar.
#[allow(unsafe_code)]
fn place_tab_bar(window: &NSWindow, tint: Option<&NSColor>) -> bool {
    if window.tabbedWindows().is_none_or(|tabs| tabs.count() < 2) {
        return false;
    }
    let Some(content) = window.contentView() else { return true };
    // SAFETY: the content view's superview is the window's live frame view, read on the main thread.
    let Some(frame) = (unsafe { content.superview() }) else { return true };
    let (Some(titlebar), Some(bar), Some(zoom)) = (
        first_named(&frame, "NSTitlebarView"),
        first_named(&frame, "NSTabBar"),
        window.standardWindowButton(objc2_app_kit::NSWindowButton::ZoomButton),
    ) else {
        return true;
    };
    // SAFETY: as above, the bar is a live view of this window.
    let placed = unsafe { bar.superview() }.is_some_and(|parent| std::ptr::eq(Retained::as_ptr(&parent), Retained::as_ptr(&titlebar)));
    if !placed {
        for accessory in window.titlebarAccessoryViewControllers().iter() {
            if bar.isDescendantOf(&accessory.view()) {
                accessory.setHidden(true);
            }
        }
        bar.removeFromSuperview();
        titlebar.addSubview(&bar);
        let lights = zoom.convertRect_toView(zoom.bounds(), Some(&titlebar));
        let x = lights.origin.x + lights.size.width + 10.0;
        let height = bar.frame().size.height;
        bar.setTranslatesAutoresizingMaskIntoConstraints(true);
        bar.setFrame(objc2_foundation::NSRect::new(
            objc2_foundation::NSPoint::new(x, lights.origin.y + (lights.size.height - height) / 2.0),
            objc2_foundation::NSSize::new((titlebar.bounds().size.width - x - 6.0).max(0.0), height),
        ));
        bar.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewMinYMargin);
    }
    let Some(tint) = tint else { return true };
    let mut track = Vec::new();
    views_named(&bar, "NSSubduedGlassEffectView", &mut track);
    for glass in track {
        if let Some(fill) = glass.subviews().firstObject() {
            fill.setHidden(true);
        }
    }
    let mut tabs = Vec::new();
    views_named(&bar, "NSGlassEffectView", &mut tabs);
    for glass in tabs {
        // SAFETY: `NSGlassEffectView` (macOS 26+) answers `setTintColor:`, which copies the colour;
        // the views were found by that class name on the main thread.
        let _: () = unsafe { objc2::msg_send![&*glass, setTintColor: tint] };
    }
    true
}

/// Keeps `window`'s native tab bar in its titlebar row, its selected tab tinted `tint` (sRGB
/// components), from now until the window closes, telling `shown` whenever the bar appears or
/// goes; calling again replaces the tint and the handler.
#[allow(unsafe_code)]
pub(crate) fn tabs_in_titlebar(
    window: &winit::window::Window,
    tint: Option<[f32; 4]>,
    shown: Rc<dyn Fn(bool)>,
) -> bool {
    let Some(_mtm) = MainThreadMarker::new() else { return false };
    let Some(ns) = super::ns_window(window) else { return false };
    if ns.is_panel() {
        return false;
    }
    let tint = tint.map(|[r, g, b, a]| {
        NSColor::colorWithSRGBRed_green_blue_alpha(f64::from(r), f64::from(g), f64::from(b), f64::from(a))
    });
    let center = NSNotificationCenter::defaultCenter();
    INLINE_TABS.with(|slot| {
        let mut windows = slot.borrow_mut();
        windows.retain(|entry| {
            let alive = entry.window.load().is_some_and(|w| !std::ptr::eq(Retained::as_ptr(&w), Retained::as_ptr(&ns)));
            if !alive {
                // SAFETY: the token came from this centre's `addObserverForName:…`.
                unsafe { center.removeObserver(entry.observer.as_ref()) };
            }
            alive
        });
        let weak = Weak::from_retained(&ns);
        let was = Rc::new(std::cell::Cell::new(place_tab_bar(&ns, tint.as_deref())));
        shown(was.get());
        let block = block2::RcBlock::new(move |_: std::ptr::NonNull<NSNotification>| {
            drop(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if let Some(window) = weak.load() {
                    let now = place_tab_bar(&window, tint.as_deref());
                    if was.replace(now) != now {
                        shown(now);
                    }
                }
            })));
        });
        let object: &AnyObject = &ns;
        // SAFETY: AppKit exports immutable, process-lifetime notification names and posts window
        // updates synchronously on the main thread; the token is removed when the window is
        // gone or the tint replaced.
        let observer = unsafe {
            center.addObserverForName_object_queue_usingBlock(Some(NSWindowDidUpdateNotification), Some(object), None, &block)
        };
        windows.push(InlineTabs { window: Weak::from_retained(&ns), observer });
    });
    true
}
