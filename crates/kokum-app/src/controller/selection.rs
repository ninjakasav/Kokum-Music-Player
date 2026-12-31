//! Selecting tracks in the list that is shown, and what can be done with them.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use slint::{ComponentHandle, Model};

use super::Controller;
use crate::model::ItemModel;
use crate::selection::{Pick, Selection};
use crate::{App, MainWindow, Page, TrackAction, TrackList};

/// Which of the keys for selecting are held.
#[derive(Clone, Copy, Default)]
pub(super) struct Keys {
    pub control: bool,
    pub shift: bool,
}

#[derive(Default)]
pub(super) struct Selecting {
    selection: RefCell<Selection>,
    /// The list that it belongs to.
    list: Cell<Option<TrackList>>,
    keys: Cell<Keys>,
}

impl Controller {
    pub(super) fn connect_selection(self: &Rc<Self>, ui: &MainWindow) {
        let selection = ui.global::<crate::Selection>();
        connect!(self, selection.on_pick, |c, list, row| c.pick(list, row as usize));
        connect!(self, selection.on_toggle, |c, list, row| {
            c.change_selection(list, |s, rows| s.pick(rows, row as usize, Pick::Toggle));
        });
        connect!(self, selection.on_all, |c| c.select_all());
        connect!(self, selection.on_clear, |c| c.clear_selection());
        connect!(self, selection.on_act, |c, action| c.act_on_selection(action));
        connect!(self, selection.on_add_to_playlist, |c, playlist| {
            c.add_to_playlist(c.selected(), playlist.into());
        });
        connect!(self, selection.on_new_playlist, |c| c.new_playlist(c.selected()));
    }

    /// While one of these keys is held, a click selects.
    #[cfg_attr(phone, expect(dead_code, reason = "a finger holds no keys"))]
    pub(super) fn keys_held(&self, keys: Keys) {
        self.selecting.keys.set(keys);
        let picking = keys.control || keys.shift;
        self.with_selection(|s| s.set_picking(picking));
    }

    fn with_selection(&self, f: impl FnOnce(crate::Selection)) {
        if let Some(ui) = self.ui.upgrade() {
            f(ui.global::<crate::Selection>());
        }
    }

    fn with_list<T>(&self, list: TrackList, f: impl FnOnce(&ItemModel) -> T) -> Option<T> {
        match list {
            TrackList::Page => Some(f(&self.browser.shown())),
            TrackList::Expanded => Some(f(&self.expanded.borrow().clone())),
            TrackList::Queue => {
                let queue = self.ui.upgrade()?.global::<App>().get_queue();
                queue.as_any().downcast_ref::<ItemModel>().map(f)
            }
        }
    }

    /// The list of tracks that is on the screen.
    fn visible_list(&self) -> Option<TrackList> {
        let app = self.ui.upgrade()?;
        let app = app.global::<App>();
        match app.get_page() {
            Page::Home if app.get_queue_only() || app.get_expanded() == app.get_queue_title() => {
                Some(TrackList::Queue)
            }
            Page::Home => (!app.get_expanded().is_empty()).then_some(TrackList::Expanded),
            Page::Settings | Page::Stats => None,
            _ => (!app.get_list_is_groups()).then_some(TrackList::Page),
        }
    }

    fn pick(&self, list: TrackList, row: usize) {
        let keys = self.selecting.keys.get();
        let pick = if keys.shift { Pick::Range { add: keys.control } } else { Pick::Toggle };
        self.change_selection(list, |s, rows| s.pick(rows, row, pick));
    }

    /// For the demo.
    pub fn select_rows(&self, rows: &[usize]) {
        for &row in rows {
            self.change_selection(TrackList::Page, |s, ids| s.pick(ids, row, Pick::Toggle));
        }
    }

    fn select_all(&self) {
        if let Some(list) = self.visible_list() {
            self.change_selection(list, Selection::all);
        }
    }

    fn change_selection(&self, list: TrackList, change: impl FnOnce(&mut Selection, &[i64])) {
        if self.selecting.list.get() != Some(list) {
            self.clear_selection();
            self.selecting.list.set(Some(list));
        }
        let rows = self.with_list(list, ItemModel::ids).unwrap_or_default();
        change(&mut self.selecting.selection.borrow_mut(), &rows);
        self.show_selection();
    }

    pub(super) fn clear_selection(&self) {
        self.selecting.selection.borrow_mut().clear();
        self.show_selection();
        self.selecting.list.set(None);
    }

    /// After the list was loaded again: what isn't there any more isn't selected either.
    pub(super) fn keep_selection(&self, list: TrackList) {
        if self.selecting.list.get() == Some(list) {
            self.change_selection(list, Selection::keep);
        }
    }

    /// Also after a selected track has changed.
    pub(super) fn show_selection(&self) {
        let Some(list) = self.selecting.list.get() else { return };
        let ids = self.selecting.selection.borrow().ids().clone();
        let all = self.with_list(list, |model| {
            model.select(&ids);
            (model.all_selected(|t| t.favorite), model.all_selected(|t| t.kept))
        });
        let (favorites, kept) = all.unwrap_or_default();
        self.with_selection(|s| {
            s.set_count(ids.len() as i32);
            s.set_all_favorites(favorites);
            s.set_all_kept(kept);
        });
    }

    /// In the order of the list.
    fn selected(&self) -> Vec<i64> {
        let Some(list) = self.selecting.list.get() else { return Vec::new() };
        let mut ids = self.with_list(list, ItemModel::ids).unwrap_or_default();
        let selection = self.selecting.selection.borrow();
        ids.retain(|id| selection.ids().contains(id));
        ids
    }

    fn act_on_selection(&self, action: TrackAction) {
        self.track_action(action, self.selected());
    }

    /// The rows to move when this one is dragged: all that are selected, if it is one of them.
    pub(super) fn rows_to_move(&self, list: TrackList, track: i64, row: usize) -> Vec<(usize, i64)> {
        let ids = self.with_list(list, ItemModel::ids).unwrap_or_default();
        if ids.get(row) != Some(&track) {
            return Vec::new();
        }
        let selection = self.selecting.selection.borrow();
        let selected = selection.ids();
        if self.selecting.list.get() != Some(list) || !selected.contains(&track) {
            return vec![(row, track)];
        }
        // The current track of the queue stays where it is.
        let first = usize::from(list == TrackList::Queue);
        ids.into_iter().enumerate().skip(first).filter(|(_, id)| selected.contains(id)).collect()
    }
}
