//! Home's sections, the one that fills the page, and the sidebar's recent albums.

use kokum_core::{Library, LibraryTrack, Result, TrackQuery};
use slint::{ComponentHandle, ModelRc, VecModel};

use super::{Controller, HIDDEN_SECTIONS, Hidden, HomeSection, SECTIONS};
use crate::model::{ItemModel, Rows};
use crate::{App, Section, SectionChoice, TrackList};

/// Tracks a Home section queues when one of them is played; four are shown.
const SECTION: u32 = 50;
/// Albums in the sidebar.
const RECENT_ALBUMS: u32 = 12;

impl Controller {
    pub(super) fn open_recent_album(&self, row: usize) {
        let album = self.recent_albums.borrow().group(row);
        if let Some(album) = album {
            self.show_album(album);
        }
    }

    pub(super) fn see_all(&self, section: usize) {
        let Some((title, query)) = self.sections.borrow().get(section).map(|s| (s.title, s.query.clone()))
        else {
            return;
        };
        self.show_page(title, query);
    }

    /// `all` also draws new random tracks.
    pub(super) fn refresh_home(&self, all: bool) {
        let current = self.listening.borrow().song().map(|t| t.id);
        let mut wanted = vec![
            ("Recently Played", TrackQuery::RecentlyPlayed),
            ("Most Played", TrackQuery::MostPlayed),
            ("Recently Added", TrackQuery::RecentlyAdded),
        ];
        wanted.extend(current.map(|id| ("Similar", TrackQuery::Similar(id))));
        wanted.push(("Random Tracks", TrackQuery::Random));
        let hidden = self.hidden_sections.get();
        wanted.retain(|(title, _)| !SECTIONS.iter().zip(hidden).any(|((t, _), hidden)| t == title && hidden));
        // Random order must not change under the pointer, so those lists are kept while they apply.
        let kept: Vec<_> = self
            .sections
            .borrow()
            .iter()
            .filter(|s| !all && matches!(s.query, TrackQuery::Random | TrackQuery::Similar(_)))
            .map(|s| (s.query.clone(), s.model.tracks()))
            .collect();
        let load = move |library: &Library| {
            let db = library.db();
            let empty = db.tracks(&TrackQuery::RecentlyAdded, Some(1))?.is_empty();
            let sections = wanted
                .into_iter()
                .map(|(title, query)| {
                    let tracks = match kept.iter().find(|(q, t)| *q == query && !t.is_empty()) {
                        Some((_, tracks)) => tracks.clone(),
                        None => db.tracks(&query, Some(SECTION))?,
                    };
                    Ok((title, query, tracks))
                })
                .collect::<Result<Vec<_>>>()?;
            Ok((sections, empty))
        };
        self.query(load, |c, (loaded, empty)| {
            let sections: Vec<_> = loaded
                .into_iter()
                .filter(|(_, _, tracks)| !tracks.is_empty())
                .map(|(title, query, tracks)| HomeSection {
                    title,
                    query,
                    model: ItemModel::new(Rows::Tracks(tracks), &c.artwork),
                })
                .collect();
            let items: Vec<_> = sections
                .iter()
                .map(|s| Section {
                    title: s.title.into(),
                    show_plays: s.query == TrackQuery::MostPlayed,
                    items: s.model.clone().into(),
                })
                .collect();
            c.with_app(|app| {
                app.set_library_empty(empty);
                app.set_sections(ModelRc::new(VecModel::from(items)));
            });
            *c.sections.borrow_mut() = sections;
            c.refresh_expanded();
        });
    }

    pub fn expand(&self, title: &str) {
        self.with_app(|app| app.set_expanded(title.into()));
        self.refresh_expanded();
    }

    /// Follows the section's changes. As long as it has the same tracks, its scroll position stays.
    fn refresh_expanded(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let app = ui.global::<App>();
        let title = app.get_expanded();
        if title.is_empty() || title == app.get_queue_title() {
            return;
        }
        let Some(tracks) =
            self.sections.borrow().iter().find(|s| s.title == title.as_str()).map(|s| s.model.tracks())
        else {
            return app.set_expanded("".into());
        };
        let ids = |tracks: &[LibraryTrack]| tracks.iter().map(|t| t.id).collect::<Vec<_>>();
        if ids(&self.expanded.borrow().tracks()) == ids(&tracks) {
            crate::model::tracks_changed(&tracks);
        } else {
            *self.expanded.borrow_mut() = ItemModel::new(Rows::Tracks(tracks), &self.artwork);
        }
        app.set_expanded_items(self.expanded.borrow().clone().into());
        self.keep_selection(TrackList::Expanded);
    }

    pub(super) fn refresh_recent_albums(&self) {
        self.query(
            |library| library.db().recent_albums(RECENT_ALBUMS),
            |c, albums| {
                let model = ItemModel::new(Rows::Groups(albums), &c.artwork);
                c.with_app(|app| app.set_recent_albums(model.clone().into()));
                *c.recent_albums.borrow_mut() = model;
            },
        );
    }

    pub fn toggle_section(&self, section: usize) {
        let mut hidden = self.hidden_sections.get();
        let Some(changed) = hidden.get_mut(section) else { return };
        *changed = !*changed;
        self.show_sections(hidden);
        self.save(vec![(HIDDEN_SECTIONS, hidden_names(hidden))]);
        self.refresh_home(false);
    }

    pub(super) fn show_sections(&self, hidden: Hidden) {
        self.hidden_sections.set(hidden);
        let choice = |((title, _), hidden): (&(&str, &str), bool)| SectionChoice {
            title: (*title).into(),
            shown: !hidden,
        };
        let choices = VecModel::from_iter(SECTIONS.iter().zip(hidden).map(choice));
        self.with_app(|app| {
            app.set_section_choices(ModelRc::new(choices));
            app.set_queue_only(hidden.iter().all(|h| *h));
        });
    }
}

fn hidden_names(hidden: Hidden) -> String {
    let names = SECTIONS.iter().zip(hidden).filter(|(_, hidden)| *hidden).map(|((_, name), _)| *name);
    names.collect::<Vec<_>>().join(" ")
}

pub(super) fn hidden_sections(names: &str) -> Hidden {
    SECTIONS.map(|(_, name)| names.split(' ').any(|n| n == name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_sections_are_remembered() {
        assert_eq!(hidden_sections(""), [false; 5]);
        assert_eq!(hidden_sections("similar gone"), [false, false, false, true, false]);
        for hidden in [[false; 5], [true; 5], [true, false, true, false, true]] {
            assert_eq!(hidden_sections(&hidden_names(hidden)), hidden);
        }
    }
}
