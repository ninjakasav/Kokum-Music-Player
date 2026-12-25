//! Library sources: adding, syncing and removing them.

use kokum_core::{Error, FieldKind, PlaylistSync};
use slint::{ModelRc, SharedString, VecModel};

use super::texts::playlist_status;
use super::texts::sentence;
use super::{Controller, post};
use crate::model::count;
use crate::{FieldItem, ProviderItem, SourceItem};

impl Controller {
    pub(super) fn show_providers(&self) {
        let providers: Vec<_> = self
            .library
            .registry()
            .iter()
            .map(|p| {
                let fields: Vec<_> = p
                    .fields
                    .iter()
                    .map(|f| FieldItem {
                        key: f.key.into(),
                        label: f.label.into(),
                        placeholder: f.placeholder.into(),
                        secret: f.kind == FieldKind::Secret,
                    })
                    .collect();
                ProviderItem {
                    kind: p.kind.into(),
                    name: p.name.into(),
                    description: p.description.into(),
                    note: p.note.into(),
                    fields: ModelRc::new(VecModel::from(fields)),
                }
            })
            .collect();
        self.with_app(|app| app.set_providers(ModelRc::new(VecModel::from(providers))));
    }

    pub(super) fn refresh_sources(&self) {
        self.query(
            |library| {
                let sources = library.db().sources()?;
                Ok(sources.into_iter().map(|s| (library.playlist_sync(&s), s)).collect::<Vec<_>>())
            },
            |c, sources| {
                let (syncing, playlist_syncs) = (c.syncing.borrow(), c.playlist_syncs.borrow());
                let items: Vec<_> = sources
                    .into_iter()
                    .map(|(mode, s)| {
                        let provider = c.library.registry().get(&s.kind).ok();
                        let kind = provider.map_or(s.kind.as_str(), |d| d.name).into();
                        let playlist_syncing = playlist_syncs.contains(&s.id);
                        let syncing = syncing.contains(&s.id);
                        let tracks = count(s.track_count as usize);
                        SourceItem {
                            note: provider.map_or("", |d| d.note).into(),
                            playlist_mode: mode as i32,
                            playlist_most: provider.map_or(PlaylistSync::Off, |d| d.playlists) as i32,
                            playlist_status: playlist_status(mode, &s).into(),
                            playlist_failed: mode != PlaylistSync::Off
                                && s.playlists_error.is_some()
                                && !playlist_syncing,
                            playlist_syncing,
                            id: s.id as i32,
                            name: s.name.into(),
                            kind,
                            failed: s.error.is_some() && !syncing,
                            status: match s.error.filter(|_| !syncing) {
                                Some(error) => format!("{tracks}. {error}").into(),
                                None if s.track_count == 0 && s.synced_at.is_some() && !syncing => {
                                    "No music found. Check that this source has a music library you can open."
                                        .into()
                                }
                                None => SharedString::from(tracks),
                            },
                            syncing,
                        }
                    })
                    .collect();
                c.with_app(|app| app.set_sources(ModelRc::new(VecModel::from(items))));
            },
        );
    }

    pub(super) fn clear_form(&self) {
        self.form.borrow_mut().clear();
        self.with_app(|app| {
            app.set_source_error("".into());
            app.set_source_name("".into());
        });
    }

    pub(super) fn add_source(&self, kind: String, name: String) {
        let settings = self.form.borrow().clone();
        self.with_app(|app| {
            app.set_adding(true);
            app.set_source_error("".into());
        });
        self.spawn(
            move |library| library.add_source(&kind, &name, &settings),
            |c, result| {
                c.with_app(|app| app.set_adding(false));
                match result {
                    Ok(id) => {
                        c.clear_form();
                        // New rows reset the form's text fields.
                        c.show_providers();
                        c.sync(id);
                    }
                    Err(e) => c.with_app(|app| app.set_source_error(sentence(&e).into())),
                }
            },
        );
    }

    pub(super) fn sync(&self, id: i64) {
        if !self.syncing.borrow_mut().insert(id) {
            return;
        }
        self.refresh_sources();
        self.spawn(
            move |library| library.sync(id, &mut |_| post(|c| c.refresh_sources())),
            move |c, result| {
                c.syncing.borrow_mut().remove(&id);
                match result {
                    // Removed during the sync; `remove_source` has refreshed everything.
                    Err(Error::NotFound(_)) => return,
                    Err(e) => log::warn!("source {id} wasn't synced: {e}"),
                    Ok(_) => {}
                }
                c.artwork.retry_missing();
                c.library_changed();
                let current = c.listening.borrow().track.as_ref().map(|t| t.id);
                c.tracks_changed(current.into_iter().collect());
            },
        );
    }

    pub(super) fn remove_source(&self, id: i64) {
        self.spawn(
            move |library| library.remove_source(id),
            move |c, result| {
                if let Err(e) = result {
                    return c.message(&e.to_string());
                }
                c.player.remove_source(id);
                let disk = c.artwork.disk().clone();
                c.spawn(
                    move |library| {
                        let left = library.db().sources().map(|s| s.iter().map(|s| s.id).collect::<Vec<_>>());
                        if let Ok(left) = left {
                            disk.clean(&left, u64::MAX);
                        }
                    },
                    |_, ()| {},
                );
                // Otherwise Home shows the removed tracks until its next refresh is done.
                c.sections.borrow_mut().clear();
                c.with_app(|app| app.set_sections(ModelRc::default()));
                c.library_changed();
            },
        );
    }
}
