//! Smart playlists: their place in the sidebar, their page and the editor for their rules.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use kokum_core::db::Db;
use kokum_core::smart::{Rules, SmartEntry, SmartPlaylist};
use kokum_core::{Library, LibraryTrack, Result, TrackQuery};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use super::Controller;
use crate::latest::Latest;
use crate::model::{ItemModel, Rows, count};
use crate::rules::{self, Choices, Draft, Input, SORTS, SUBJECTS};
use crate::{Dialog, Item, MainWindow, Page, RuleInput, RuleItem, Smart};

/// The editor, and what the sidebar shows.
#[derive(Default)]
pub(super) struct SmartState {
    playlists: RefCell<Vec<SmartPlaylist>>,
    /// The one that is edited; none for a new one.
    edited: Cell<Option<i64>>,
    drafts: RefCell<Vec<Draft>>,
    rows: Rc<VecModel<RuleItem>>,
    choices: RefCell<Choices>,
    counted: Latest,
}

fn choices(db: &Db) -> Result<Choices> {
    let sources = db.sources()?.into_iter().map(|s| (s.id, s.name)).collect();
    Ok(Choices { languages: db.languages()?, sources })
}

fn texts<'a>(texts: impl IntoIterator<Item = &'a str>) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from_iter(texts.into_iter().map(SharedString::from)))
}

impl Controller {
    pub(super) fn connect_smart(self: &Rc<Self>, ui: &MainWindow) {
        let smart = ui.global::<Smart>();
        smart.set_subjects(texts(SUBJECTS.map(|(_, name)| name)));
        smart.set_sorts(texts(SORTS.map(|(_, name, _)| name)));
        smart.set_rules(self.smart.rows.clone().into());
        connect!(self, smart.on_open, |c, id| c.open_smart(id.into()));
        connect!(self, smart.on_create, |c| c.edit_smart(None));
        connect!(self, smart.on_edit_open, |c| c.edit_smart(c.open_smart_id()));
        connect!(self, smart.on_copy_open, |c| {
            if let Some(id) = c.open_smart_id() {
                c.copy_smart(id);
            }
        });
        connect!(self, smart.on_add_rule, |c| c.add_rule());
        connect!(self, smart.on_remove_rule, |c, row| c.remove_rule(row as usize));
        connect!(self, smart.on_set_subject, |c, row, subject| {
            c.change_rule(row, true, |d| d.change_subject(subject as usize));
        });
        connect!(self, smart.on_set_test, |c, row, test| c
            .change_rule(row, true, |d| d.test = test as usize));
        connect!(self, smart.on_set_choice, |c, row, choice| {
            c.change_rule(row, true, |d| d.choice = choice as usize);
        });
        // The fields show what is typed by themselves.
        connect!(self, smart.on_set_text, |c, row, text| c.change_rule(row, false, |d| d.text = text.into()));
        connect!(self, smart.on_set_to, |c, row, text| c.change_rule(row, false, |d| d.to = text.into()));
        connect!(self, smart.on_set_sort, |c, sort| {
            let descending = SORTS.get(sort as usize).is_some_and(|(.., descending)| *descending);
            c.with_smart(|smart| {
                smart.set_sort(sort);
                smart.set_descending(descending);
            });
            c.check_rules();
        });
        connect!(self, smart.on_changed, |c| c.check_rules());
        connect!(self, smart.on_save, |c| c.save_smart());
    }

    fn with_smart<T>(&self, f: impl FnOnce(Smart) -> T) -> Option<T> {
        self.ui.upgrade().map(|ui| f(ui.global::<Smart>()))
    }

    pub(super) fn smart_playlist(&self, id: i64) -> Option<SmartPlaylist> {
        self.smart.playlists.borrow().iter().find(|p| p.id == id).cloned()
    }

    /// The smart playlist whose page is shown.
    fn open_smart_id(&self) -> Option<i64> {
        self.is_on(Page::Smart).then(|| self.with_smart(|smart| smart.get_current().into()))?
    }

    /// Brings all of them up to date, also the one that is open. Without a change its list keeps its place.
    pub fn refresh_smart(&self) {
        let open = self.open_smart_id();
        let load = move |library: &Library| {
            let db = library.db();
            let entries = db.smart_entries(kokum_core::now())?;
            let is_there = |id: &i64| entries.iter().any(|e| e.playlist.id == *id);
            let tracks = match open.filter(is_there) {
                Some(id) => db.tracks(&TrackQuery::Smart(id), None)?,
                None => Vec::new(),
            };
            let choices = if open.is_some() { choices(&db)? } else { Choices::default() };
            Ok((entries, tracks, choices))
        };
        self.query(load, move |c, (entries, tracks, choices)| {
            c.show_smart_entries(entries);
            let Some(id) = open.filter(|_| c.open_smart_id() == open) else { return };
            let Some(playlist) = c.smart_playlist(id) else { return c.navigate(Page::Home) };
            c.show_smart_note(&playlist, choices);
            let ids = |tracks: &[LibraryTrack]| tracks.iter().map(|t| t.id).collect::<Vec<_>>();
            if ids(&tracks) == ids(&c.browser.all_tracks()) {
                c.title(&playlist.name);
            } else {
                c.show_tracks(&playlist.name, TrackQuery::Smart(id));
            }
        });
    }

    fn show_smart_entries(&self, entries: Vec<SmartEntry>) {
        *self.smart.playlists.borrow_mut() = entries.iter().map(|e| e.playlist.clone()).collect();
        let rows = entries.into_iter().map(|e| (e.playlist, Some(e.track_count), e.covers)).collect();
        let model = ItemModel::new(Rows::Smart(rows), &self.artwork);
        self.with_smart(|smart| {
            smart.set_playlists(model.into());
            self.place_smart(&smart);
        });
    }

    fn place_smart(&self, smart: &Smart) {
        let current = i64::from(smart.get_current());
        let row = self.smart.playlists.borrow().iter().position(|p| p.id == current);
        smart.set_row(row.map_or(-1, |row| row as i32));
    }

    fn show_smart_note(&self, playlist: &SmartPlaylist, choices: Choices) {
        let note = match &playlist.rules {
            Some(rules) => rules::describe(rules, &choices.with(rules)),
            None => "A newer version of Kokum made these rules. Update Kokum to see the tracks.".into(),
        };
        self.with_smart(|smart| {
            smart.set_note(note.into());
            smart.set_known(playlist.rules.is_some());
        });
    }

    pub fn open_smart(&self, id: i64) {
        self.query(
            move |library| {
                let db = library.db();
                Ok((db.smart_playlists()?, choices(&db)?))
            },
            move |c, (playlists, choices)| {
                let Some(playlist) = playlists.into_iter().find(|p| p.id == id) else { return };
                c.show_lyrics(false);
                c.with_app(|app| {
                    app.set_page(Page::Smart);
                    app.set_search_text("".into());
                    app.set_playlist(-1);
                });
                c.with_smart(|smart| {
                    smart.set_current(id as i32);
                    c.place_smart(&smart);
                });
                c.show_smart_note(&playlist, choices);
                c.show_tracks(&playlist.name, TrackQuery::Smart(id));
            },
        );
    }

    /// Opens the editor, for a new one without an id.
    pub fn edit_smart(&self, id: Option<i64>) {
        let playlist = id.and_then(|id| self.smart_playlist(id));
        let (name, rules) = match playlist {
            Some(SmartPlaylist { rules: None, .. }) => {
                return self
                    .message("A newer version of Kokum made these rules, so this one can't change them");
            }
            Some(SmartPlaylist { name, rules: Some(rules), .. }) => (name, Some(rules)),
            None if id.is_some() => return,
            None => (String::new(), None),
        };
        self.query(
            |library| choices(&library.db()),
            move |c, choices| {
                let choices = rules.iter().fold(choices, Choices::with);
                // A new one begins with one rule.
                let drafts =
                    rules.as_ref().map_or_else(|| vec![Draft::new(0)], |r| rules::drafts(r, &choices));
                let rules = rules.unwrap_or_default();
                c.smart.edited.set(id);
                *c.smart.drafts.borrow_mut() = drafts;
                *c.smart.choices.borrow_mut() = choices;
                c.show_rules();
                c.with_smart(|smart| {
                    smart.set_name(name.into());
                    smart.set_is_new(id.is_none());
                    smart.set_all(rules.all);
                    let sort = SORTS.iter().position(|(sort, ..)| *sort == rules.sort).unwrap_or_default();
                    smart.set_sort(sort as i32);
                    smart.set_descending(rules.descending);
                    smart.set_limit(rules.limit.map(|l| l.to_string()).unwrap_or_default().into());
                    smart.set_editing(true);
                });
                c.check_rules();
            },
        );
    }

    fn rule_item(&self, draft: &Draft) -> RuleItem {
        let choices = draft.choices(&self.smart.choices.borrow());
        RuleItem {
            subject: draft.subject as i32,
            tests: texts(draft.tests().iter().copied()),
            test: draft.test as i32,
            input: match draft.input() {
                Input::Text => RuleInput::Text,
                Input::Range => RuleInput::Range,
                Input::Days => RuleInput::Days,
                Input::Choice => RuleInput::Choice,
                Input::Nothing => RuleInput::Nothing,
            },
            text: (&draft.text).into(),
            to: (&draft.to).into(),
            unit: draft.unit().into(),
            choices: texts(choices.iter().map(String::as_str)),
            choice: draft.choice as i32,
        }
    }

    fn show_rules(&self) {
        let rows: Vec<_> = self.smart.drafts.borrow().iter().map(|d| self.rule_item(d)).collect();
        self.smart.rows.set_vec(rows);
    }

    fn add_rule(&self) {
        let draft = Draft::new(0);
        self.smart.rows.push(self.rule_item(&draft));
        self.smart.drafts.borrow_mut().push(draft);
        self.check_rules();
    }

    fn remove_rule(&self, row: usize) {
        let there = row < self.smart.drafts.borrow().len();
        if there {
            self.smart.drafts.borrow_mut().remove(row);
            self.smart.rows.remove(row);
            self.check_rules();
        }
    }

    fn change_rule(&self, row: i32, redraw: bool, change: impl FnOnce(&mut Draft)) {
        let row = row as usize;
        let changed = self.smart.drafts.borrow_mut().get_mut(row).map(|draft| {
            change(draft);
            draft.clone()
        });
        if let Some(draft) = changed {
            if redraw {
                slint::Model::set_row_data(&*self.smart.rows, row, self.rule_item(&draft));
            }
            self.check_rules();
        }
    }

    /// What the editor holds, or what is missing.
    fn edited_rules(&self) -> Result<Rules, String> {
        let conditions = rules::conditions(&self.smart.drafts.borrow(), &self.smart.choices.borrow())?;
        let options = self.with_smart(|smart| {
            let sort = SORTS.get(smart.get_sort() as usize).map_or(SORTS[0].0, |(sort, ..)| *sort);
            (smart.get_all(), sort, smart.get_descending(), smart.get_limit())
        });
        let (all, sort, descending, limit) = options.ok_or("the window is closed")?;
        Ok(Rules { all, conditions, sort, descending, limit: rules::limit(&limit)?, ..Rules::default() })
    }

    /// Shows how many tracks the rules find, or why they can't be saved yet.
    fn check_rules(&self) {
        let ticket = self.smart.counted.next();
        match self.edited_rules() {
            Err(problem) => {
                self.with_smart(|smart| {
                    smart.set_complete(false);
                    smart.set_status(problem.into());
                });
            }
            Ok(rules) => {
                self.with_smart(|smart| smart.set_complete(true));
                self.query(
                    move |library| library.db().count_smart(&rules, kokum_core::now()),
                    move |c, found| {
                        if c.smart.counted.is(ticket) {
                            c.with_smart(|smart| smart.set_status(format!("{} now", count(found)).into()));
                        }
                    },
                );
            }
        }
    }

    fn save_smart(&self) {
        let Some(name) = self.with_smart(|smart| smart.get_name().trim().to_owned()) else { return };
        let Some(rules) = self.edited_rules().ok().filter(|_| !name.is_empty()) else { return };
        let id = self.smart.edited.get();
        self.with_smart(|smart| smart.set_editing(false));
        self.query(
            move |library| library.db().save_smart_playlist(id, &name, &rules),
            |c, id| {
                c.open_smart(id);
                c.refresh_smart();
            },
        );
    }

    /// Makes a playlist of the tracks that are in it now. It syncs like any other.
    pub(super) fn copy_smart(&self, id: i64) {
        let Some(playlist) = self.smart_playlist(id) else { return };
        self.query(
            move |library| library.db().tracks(&TrackQuery::Smart(id), None),
            move |c, tracks| {
                if tracks.is_empty() {
                    c.message("There are no tracks in it to save");
                } else {
                    c.create_playlist(playlist.name, tracks.iter().map(|t| t.id).collect(), false);
                }
            },
        );
    }

    pub(super) fn ask_to_remove_smart(&self, id: i64, item: &Item) {
        self.editor.edited.set(id);
        self.open_dialog(Dialog::RemoveSmart, item, "");
        let note = "and its rules will be removed. The tracks stay in your library.";
        self.with_app(|app| {
            app.set_dialog_note(format!("\u{201c}{}\u{201d} {note}", item.title).into());
        });
    }

    pub(super) fn remove_smart(&self, id: i64) {
        self.query(move |library| library.db().remove_smart_playlist(id), |c, ()| c.refresh_smart());
    }
}
