//! The window on a phone: there is only one, and the system decides about it. It has tabs, and a way back
//! through what was opened from them.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use kokum_core::Library;
use slint::{ComponentHandle, Model};

use super::Controller;
use crate::phone::{Answer, Wish};
use crate::{MainWindow, NetworkStep, Page, Phone, Sources, Tab, Theme, platform};

/// Opens a page again.
type Again = Rc<dyn Fn(&Rc<Controller>)>;

/// What was opened from a tab's own page, one from the other. The last one is on the screen.
struct Trail<T> {
    steps: Vec<Step<T>>,
}

struct Step<T> {
    page: T,
    /// How far the page before it was scrolled.
    left_at: f32,
}

impl<T> Default for Trail<T> {
    fn default() -> Self {
        Self { steps: Vec::new() }
    }
}

impl<T> Trail<T> {
    fn open(&mut self, page: T, left_at: f32) {
        self.steps.push(Step { page, left_at });
    }

    /// Leaves the last page. Returns the one before it, if that isn't the tab's own, and how far it was
    /// scrolled. Whoever opens it again brings it back here.
    fn back(&mut self) -> Option<(Option<Step<T>>, f32)> {
        let left = self.steps.pop()?;
        Some((self.steps.pop(), left.left_at))
    }
}

#[derive(Default)]
pub(super) struct WindowState {
    trail: RefCell<Trail<Again>>,
    /// Of the library's pages, the one that was open last.
    library: Cell<Option<Page>>,
    /// While a page is opened again: how far the one before it was scrolled.
    again: Cell<Option<f32>>,
}

#[expect(clippy::unused_self, reason = "the desktop's do something")]
impl WindowState {
    pub(super) fn is_hidden(&self, _: &slint::Window) -> bool {
        false
    }

    pub(super) fn remove_tray(&self) {}
}

#[expect(clippy::unused_self, reason = "the desktop's do something")]
impl Controller {
    /// Leaves out Kokum's own animations.
    pub fn set_calm(&self, calm: bool) {
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<Theme>().set_calm(calm);
        }
    }

    /// Keeps the tabs and everything else clear of the system's bars.
    pub fn set_bars(&self, sizes: [i32; 4]) {
        let Some(ui) = self.ui.upgrade() else { return };
        let scale = ui.window().scale_factor();
        let [top, left, bottom, right] = sizes.map(|size| size as f32 / scale);
        let phone = ui.global::<Phone>();
        phone.set_bar_top(top);
        phone.set_bar_left(left);
        phone.set_bar_bottom(bottom);
        phone.set_bar_right(right);
    }

    /// What was waiting for it goes on.
    pub fn local_network_changed(&self) {
        let missing = !platform::may_use_local_network();
        let Some(ui) = self.ui.upgrade() else { return };
        let sources = ui.global::<Sources>();
        let was_missing = sources.get_network_missing();
        sources.set_network_missing(missing);
        if missing || !was_missing {
            return;
        }
        if matches!(sources.get_network(), NetworkStep::Why | NetworkStep::Missing) {
            // The form is sent again.
            sources.set_network(NetworkStep::Allowed);
        }
        // It may have failed before this screen was there.
        for source in sources.get_items().iter().filter(|source| source.failed) {
            self.sync(source.id.into());
        }
        self.library.away().into_iter().for_each(|source| self.look_for(source));
    }

    pub fn local_network_refused(&self, answer: Answer) {
        let Some(ui) = self.ui.upgrade() else { return };
        let sources = ui.global::<Sources>();
        sources.set_network_in_settings(answer == Answer::Never);
        if answer != Answer::Yes && sources.get_network() == NetworkStep::Why {
            sources.set_network(NetworkStep::Missing);
        }
    }

    pub(super) fn connect_window(self: &Rc<Self>, ui: &MainWindow) {
        let phone = ui.global::<Phone>();
        connect!(self, phone.on_open, |c, tab| c.open_tab(tab));
        connect!(self, phone.on_back, |c| c.go_back());
        phone.on_show_licenses(|| platform::ask(Wish::Licenses));
        phone.on_open_website(|| platform::ask(Wish::Website));
    }

    fn with_phone<T>(&self, f: impl FnOnce(Phone) -> T) -> Option<T> {
        self.ui.upgrade().map(|ui| f(ui.global::<Phone>()))
    }

    /// A page is shown that belongs to a tab, or to none in particular.
    pub(super) fn at_page(&self, page: Page) {
        if page == Page::Settings {
            // They are reached from a tab, and lead back to it.
            return self.opened(|c| c.navigate(Page::Settings));
        }
        *self.window.trail.borrow_mut() = Trail::default();
        self.window.again.take();
        let tab = match page {
            Page::Home => Some(Tab::Home),
            Page::Artists | Page::Tracks | Page::Albums | Page::Genres | Page::Favorites => {
                self.window.library.set(Some(page));
                Some(Tab::Library)
            }
            _ => None,
        };
        self.with_phone(|phone| {
            phone.set_deep(false);
            phone.set_scroll_to(0.0);
            if let Some(tab) = tab {
                phone.set_tab(tab);
            }
        });
    }

    /// A page is shown that was opened from another. `again` opens it once more.
    pub(super) fn opened(&self, again: impl Fn(&Rc<Self>) + 'static) {
        let returning = self.window.again.take();
        self.with_phone(|phone| {
            let left_at = returning.unwrap_or_else(|| phone.get_scrolled());
            self.window.trail.borrow_mut().open(Rc::new(again), left_at);
            phone.set_deep(true);
            if returning.is_none() {
                phone.set_scroll_to(0.0);
            }
        });
    }

    fn open_tab(&self, tab: Tab) {
        self.uncover_page();
        match tab {
            Tab::Home => self.navigate(Page::Home),
            Tab::Library => self.navigate(self.window.library.get().unwrap_or(Page::Albums)),
            // They have lists of their own.
            Tab::Search | Tab::Playlists => {
                self.navigate(Page::Search);
                self.with_phone(|phone| phone.set_tab(tab));
            }
        }
    }

    fn go_back(self: &Rc<Self>) {
        let back = self.window.trail.borrow_mut().back();
        let tab = self.with_phone(|phone| phone.get_tab()).unwrap_or(Tab::Home);
        match back {
            Some((Some(before), scrolled)) => {
                self.window.again.set(Some(before.left_at));
                self.with_phone(|phone| phone.set_scroll_to(scrolled));
                (before.page)(self);
            }
            Some((None, _)) if tab == Tab::Home => {
                // Without other random tracks: the user knows where something was.
                self.with_app(|app| app.set_page(Page::Home));
                self.at_page(Page::Home);
                self.refresh_home(false);
            }
            Some((None, scrolled)) => {
                self.open_tab(tab);
                self.with_phone(|phone| phone.set_scroll_to(scrolled));
            }
            None if tab == Tab::Home => {
                // Leaves the app running, as Android's own apps do.
                let _ = slint::quit_event_loop();
            }
            None => self.open_tab(Tab::Home),
        }
    }

    pub(super) fn open_window(&self) -> anyhow::Result<()> {
        if let Some(ui) = self.ui.upgrade() {
            ui.show()?;
        }
        self.query(Library::source_without_password, |c, id| {
            let Some(id) = id else { return };
            if let Some(ui) = c.ui.upgrade() {
                ui.global::<Sources>().set_password_missing(true);
            }
            c.edit_source(id);
        });
        Ok(())
    }

    pub(super) fn refresh_tray(&self) {}

    pub(super) fn update_tray(&self) {}

    /// There is no mini player.
    pub(super) fn leave_mini(&self) {}

    pub fn set_mini(&self, _: bool) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_way_back_goes_through_each_page() {
        let mut trail = Trail::default();
        assert!(trail.back().is_none());
        // From a tab that was scrolled by 10 to an artist, and from there to an album.
        trail.open("artist", -10.0);
        trail.open("album", -20.0);
        let (before, scrolled) = trail.back().unwrap();
        let before = before.unwrap();
        assert_eq!((before.page, before.left_at, scrolled), ("artist", -10.0, -20.0));
        // It is opened again.
        trail.open(before.page, before.left_at);
        let (before, scrolled) = trail.back().unwrap();
        assert!(before.is_none() && trail.back().is_none());
        assert!((scrolled + 10.0).abs() < f32::EPSILON);
    }
}
