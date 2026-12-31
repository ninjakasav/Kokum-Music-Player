//! The window, the mini player and the tray icon.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use slint::winit_030::winit::event::WindowEvent as WinitEvent;
use slint::winit_030::winit::window::Window;
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{CloseRequestResponse, ComponentHandle, LogicalSize};

use super::selection::Keys;
use super::{Controller, post};
use crate::platform::place::{self, Anchor};
use crate::platform::pointer::Pointer;
use crate::platform::{is_ending, tray};
use crate::{App, CloseAction, MainWindow, Page, StartAction, Tray};

/// From a new window's first picture until the system can minimize it or put it in front.
const NEW_WINDOW: Duration = Duration::from_millis(50);
const MINI: LogicalSize = LogicalSize::new(359.0, 513.0);
/// Clicking the tray icon may take the focus from the window just before.
const CLICK: Duration = Duration::from_millis(400);
/// Each takes 8 ms.
const RESIZE_TRIES: u32 = 90;

/// Where the window is, as far as Kokum knows.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Shown {
    OnScreen,
    /// Or not opened yet.
    Minimized,
    InTray,
}

pub(super) struct WindowState {
    shown: Cell<Shown>,
    /// When it lost the focus; `None` while it has it.
    unfocused: Cell<Option<Instant>>,
    /// Minimize it as soon as it is there.
    start_minimized: Cell<bool>,
    /// Bring it to the front as soon as it is there.
    raise_new: Cell<bool>,
    /// What it goes back to from the mini player.
    full_size: Cell<Option<LogicalSize>>,
    was_maximized: Cell<bool>,
    /// It is changing its size, between the animation and the mini player.
    resizing: Cell<bool>,
    /// What was asked for last, perhaps while resizing.
    wants_mini: Cell<bool>,
    anchor: Anchor,
    corner: Cell<slint::PhysicalPosition>,
    pointer: Pointer,
    tray: RefCell<Option<Tray>>,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            shown: Cell::new(Shown::Minimized),
            unfocused: Cell::new(Some(Instant::now())),
            start_minimized: Cell::default(),
            raise_new: Cell::default(),
            full_size: Cell::default(),
            was_maximized: Cell::default(),
            resizing: Cell::default(),
            wants_mini: Cell::default(),
            anchor: Anchor::detect(),
            corner: Cell::default(),
            pointer: Pointer::default(),
            tray: RefCell::default(),
        }
    }
}

impl WindowState {
    fn on_screen(&self) -> bool {
        self.shown.get() == Shown::OnScreen
    }

    /// Nobody sees it, so nothing has to be drawn.
    pub(super) fn is_hidden(&self, window: &slint::Window) -> bool {
        self.in_tray() || window.with_winit_window(Window::is_minimized) == Some(Some(true))
    }

    fn in_tray(&self) -> bool {
        self.shown.get() == Shown::InTray
    }

    pub(super) fn remove_tray(&self) {
        self.tray.take();
    }
}

impl Controller {
    pub(super) fn connect_window(self: &Rc<Self>, ui: &MainWindow) {
        let app = ui.global::<App>();
        app.set_anchored(self.window.anchor != Anchor::Unsupported);
        connect!(self, app.on_set_mini, |c, mini| c.set_mini(mini));
        connect!(self, app.on_collapsed, |c| c.collapsed());
        connect!(self, app.on_minimize, |c| c.minimize());
        connect!(self, app.on_close, |c| c.close());
        let weak = Rc::downgrade(self);
        // From the taskbar or the keyboard, or because the session ends.
        ui.window().on_close_requested(move || {
            if let Some(c) = weak.upgrade() {
                if is_ending() { drop(slint::quit_event_loop()) } else { c.close() }
            }
            CloseRequestResponse::KeepWindowShown
        });
        let weak = Rc::downgrade(self);
        ui.window().on_winit_window_event(move |window, event| match weak.upgrade() {
            Some(c) => c.window_event(window, event),
            None => EventResult::Propagate,
        });
    }

    fn window_event(&self, window: &slint::Window, event: &WinitEvent) -> EventResult {
        if let WinitEvent::Focused(focused) = event {
            self.focus_changed(*focused);
        }
        if let WinitEvent::ModifiersChanged(keys) = event {
            let keys = keys.state();
            self.keys_held(Keys { control: keys.control_key(), shift: keys.shift_key() });
        }
        if matches!(event, WinitEvent::RedrawRequested) {
            if self.window.raise_new.take() {
                slint::Timer::single_shot(NEW_WINDOW, || post(|c| c.raise()));
            }
            if self.window.start_minimized.take() {
                slint::Timer::single_shot(NEW_WINDOW, || post(|c| c.minimize()));
            }
        }
        self.window.pointer.event(window, event)
    }

    /// Adds or removes the icon, as the settings say.
    pub(super) fn refresh_tray(self: &Rc<Self>) {
        let Some(ui) = self.ui.upgrade() else { return };
        let app = ui.global::<App>();
        let wanted = app.get_show_tray()
            || app.get_close_action() == CloseAction::Tray
            || app.get_start_action() == StartAction::Tray;
        // The demo leaves the desktop alone.
        if !wanted || self.media.borrow().is_none() && cfg!(target_os = "linux") {
            self.window.remove_tray();
            return;
        }
        let missing = self.window.tray.borrow().is_none();
        if missing && tray::available() {
            match self.new_tray() {
                Ok(tray) => *self.window.tray.borrow_mut() = Some(tray),
                Err(e) => log::warn!("no tray icon: {e}"),
            }
            self.update_tray();
        }
    }

    fn new_tray(self: &Rc<Self>) -> Result<Tray, slint::PlatformError> {
        let tray = Tray::new()?;
        macro_rules! on {
            ($callback:ident, |$c:ident| $body:expr) => {{
                let weak = Rc::downgrade(self);
                tray.$callback(move || {
                    if let Some($c) = weak.upgrade() {
                        $body;
                    }
                });
            }};
        }
        on!(on_icon_clicked, |c| c.tray_clicked());
        on!(on_toggle, |c| c.player().toggle());
        on!(on_next, |c| c.player().next());
        on!(on_previous, |c| c.player().previous());
        on!(on_show_window, |c| c.show_window());
        on!(on_hide_window, |c| c.hide_window());
        on!(on_settings, |c| {
            c.navigate(Page::Settings);
            c.show_window();
        });
        tray.on_quit(|| drop(slint::quit_event_loop()));
        tray.show()?;
        Ok(tray)
    }

    pub(super) fn update_tray(&self) {
        let (tray, Some(ui)) = (self.window.tray.borrow(), self.ui.upgrade()) else { return };
        let Some(tray) = &*tray else { return };
        let app = ui.global::<App>();
        let now = app.get_now();
        tray.set_song(if now.subtitle.is_empty() {
            now.title
        } else {
            format!("{} \u{2013} {}", now.title, now.subtitle).into()
        });
        tray.set_has_track(app.get_has_track());
        tray.set_playing(app.get_playing());
        tray.set_muted(app.get_muted() || app.get_volume() <= 0.0);
        tray.set_window_shown(self.window.on_screen());
    }

    fn tray_clicked(self: &Rc<Self>) {
        // Behind other windows it should come to the front first.
        let in_front = self.window.unfocused.get().is_none_or(|since| since.elapsed() < CLICK);
        if self.window.on_screen() && in_front { self.hide_window() } else { self.show_window() }
    }

    /// Pages are only in the full window.
    pub(super) fn leave_mini(&self) {
        if self.ui.upgrade().is_some_and(|ui| ui.global::<App>().get_compact()) {
            self.set_mini(false);
        }
    }

    /// Only a phone has a way back.
    #[expect(clippy::unused_self, reason = "the phone's does something")]
    pub(super) fn at_page(&self, _: Page) {}

    #[expect(clippy::unused_self, reason = "the phone's does something")]
    pub(super) fn opened(&self, _: impl Fn(&Rc<Self>) + 'static) {}

    /// Starts the animation; the window has the larger size throughout.
    pub fn set_mini(&self, mini: bool) {
        let Some(ui) = self.ui.upgrade() else { return };
        let (app, window) = (ui.global::<App>(), ui.window());
        self.window.wants_mini.set(mini);
        if self.window.resizing.get() {
            // Done when it has the new size.
            return;
        }
        if mini && !app.get_mini() {
            self.window.was_maximized.set(window.is_maximized());
            if !window.is_maximized() {
                self.window.full_size.set(Some(window.size().to_logical(window.scale_factor())));
            }
            app.set_compact(true);
        } else if !mini && app.get_mini() {
            let size = self.window.full_size.get().unwrap_or(LogicalSize::new(1440.0, 900.0));
            self.window.resizing.set(true);
            self.resize(window, size, self.window.was_maximized.get());
            self.when_resized(false, size, RESIZE_TRIES);
        } else {
            // It is still on its way: turn round.
            app.set_compact(mini);
        }
    }

    pub(super) fn open_window(self: &Rc<Self>) -> anyhow::Result<()> {
        let Some(ui) = self.ui.upgrade() else { return Ok(()) };
        self.refresh_tray();
        let mut start = ui.global::<App>().get_start_action();
        if start == StartAction::Tray {
            if self.can_hide() {
                self.window.shown.set(Shown::InTray);
                return Ok(());
            }
            start = StartAction::Minimized;
        }
        self.window.start_minimized.set(start == StartAction::Minimized);
        self.window.shown.set(Shown::OnScreen);
        ui.show()?;
        self.update_tray();
        Ok(())
    }

    fn focus_changed(&self, focused: bool) {
        self.window.unfocused.set((!focused).then(Instant::now));
        if focused && !self.window.in_tray() {
            self.window.shown.set(Shown::OnScreen);
            self.update_tray();
        }
    }

    fn close(self: &Rc<Self>) {
        let action = self.ui.upgrade().map(|ui| ui.global::<App>().get_close_action());
        match action {
            Some(CloseAction::Tray) => self.hide_window(),
            Some(CloseAction::Minimize) => self.minimize(),
            Some(CloseAction::Quit) | None => drop(slint::quit_event_loop()),
        }
    }

    /// The tray could have appeared or gone since the start.
    fn can_hide(self: &Rc<Self>) -> bool {
        if !tray::available() {
            self.window.remove_tray();
            return false;
        }
        self.refresh_tray();
        self.window.tray.borrow().is_some()
    }

    fn hide_window(self: &Rc<Self>) {
        if !self.can_hide() {
            self.message("There is no system tray right now, so the window was minimized.");
            return self.minimize();
        }
        self.window.shown.set(Shown::InTray);
        self.update_tray();
        if self.window.anchor == Anchor::Kwin {
            place::show_with_kwin(false, |worked| {
                post(move |c| {
                    if !worked && c.window.in_tray() {
                        c.hide_with_slint();
                    }
                });
            });
        } else {
            self.hide_with_slint();
        }
    }

    fn hide_with_slint(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        // On Wayland a new window takes its place later; without this it would get the first size.
        let window = ui.window();
        if !window.is_maximized() {
            window.set_size(window.size());
        }
        if let Err(e) = ui.hide() {
            log::warn!("the window wasn't hidden: {e}");
        }
    }

    /// Brings the window to the front, wherever it was.
    pub fn show_window(self: &Rc<Self>) {
        let Some(ui) = self.ui.upgrade() else { return };
        let minimized = self.window.shown.get() == Shown::Minimized;
        self.window.start_minimized.set(false);
        self.window.shown.set(Shown::OnScreen);
        self.update_tray();
        // Other Wayland desktops don't let an app undo that, but a new window isn't minimized.
        if minimized && self.window.anchor == Anchor::Unsupported {
            self.hide_with_slint();
        }
        self.window.raise_new.set(ui.window().with_winit_window(|_| ()).is_none());
        if let Err(e) = ui.show() {
            log::warn!("the window wasn't shown: {e}");
        }
        self.raise();
    }

    fn raise(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        if self.window.in_tray() {
            return;
        }
        if self.window.anchor == Anchor::Kwin {
            place::show_with_kwin(true, |_| {});
        } else {
            ui.window().with_winit_window(|w| {
                if self.window.anchor == Anchor::Position {
                    w.set_minimized(false);
                }
                w.focus_window();
            });
        }
    }

    /// Not through Slint, which would remember it: on Wayland nobody tells an app that its window
    /// is back, so it would count as minimized forever and couldn't be minimized again.
    fn minimize(&self) {
        if let Some(ui) = self.ui.upgrade() {
            ui.window().with_winit_window(|w| w.set_minimized(true));
            if !self.window.in_tray() {
                self.window.shown.set(Shown::Minimized);
            }
            self.update_tray();
        }
    }

    fn collapsed(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let app = ui.global::<App>();
        if app.get_compact() && !app.get_mini() {
            app.set_mini(true);
            self.window.resizing.set(true);
            self.resize(ui.window(), MINI, false);
            self.when_resized(true, MINI, RESIZE_TRIES);
        }
    }

    fn resize(&self, window: &slint::Window, size: LogicalSize, maximized: bool) {
        if self.window.anchor != Anchor::Unsupported {
            self.window.pointer.resizing(window);
        }
        if self.window.anchor == Anchor::Kwin {
            return place::with_kwin(size, maximized);
        }
        self.window.corner.set(place::top_right(window));
        window.set_maximized(false);
        self.resize_self(window, size);
        if maximized {
            window.set_maximized(true);
        }
    }

    fn resize_self(&self, window: &slint::Window, size: LogicalSize) {
        if self.window.anchor == Anchor::Position {
            place::move_to(window, self.window.corner.get(), size);
        }
        window.set_size(size);
    }

    /// The system takes a moment to resize the window.
    fn when_resized(&self, mini: bool, size: LogicalSize, tries: u32) {
        let Some(ui) = self.ui.upgrade() else { return };
        let window = ui.window();
        let small = window.size().to_logical(window.scale_factor()).width <= MINI.width + 1.0;
        // Leaving the maximized state, the system may restore the earlier size after ours was set.
        let settled = !mini || self.window.anchor == Anchor::Kwin || tries < RESIZE_TRIES / 2;
        if (small == mini && settled) || tries == 0 {
            self.window.resizing.set(false);
            // Not earlier: the larger minimum would resize the window by itself.
            ui.global::<App>().set_mini(mini);
            ui.global::<App>().set_compact(mini);
            self.window.pointer.resized(window);
            if self.window.wants_mini.get() != mini {
                self.set_mini(!mini);
            }
            return;
        }
        // KWin gets some time before the app does it without the anchor.
        if small != mini
            && (self.window.anchor != Anchor::Kwin || tries < RESIZE_TRIES / 3)
            && tries.is_multiple_of(4)
        {
            self.resize_self(window, size);
        }
        slint::Timer::single_shot(Duration::from_millis(8), move || {
            post(move |c| c.when_resized(mini, size, tries - 1));
        });
    }
}
