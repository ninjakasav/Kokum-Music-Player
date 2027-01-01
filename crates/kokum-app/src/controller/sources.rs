//! Library sources: adding, editing, syncing and removing them.

use std::rc::Rc;

use kokum_core::{
    CERTIFICATE, Error, FieldKind, Library, PlaylistSync, ProviderDescriptor, Settings, in_local_network,
};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use super::texts::{capitalized, playlist_status, sentence};
use super::{Controller, post};
use crate::model::count;
use crate::platform;
use crate::{FieldItem, MainWindow, NetworkStep, ProviderItem, SourceItem, Sources};

/// The fields of a form, with the values that a source has. The saved secrets aren't among them.
fn fields(provider: &ProviderDescriptor, values: Option<&Settings>) -> ModelRc<FieldItem> {
    let field = |f: &kokum_core::Field| {
        let secret = f.kind == FieldKind::Secret;
        FieldItem {
            key: f.key.into(),
            label: f.label.into(),
            placeholder: if secret && values.is_some() { "Unchanged" } else { f.placeholder }.into(),
            value: values.and_then(|v| v.get(f.key)).map_or("", String::as_str).into(),
            secret,
        }
    };
    ModelRc::new(VecModel::from_iter(
        provider.fields.iter().filter(|f| f.kind != FieldKind::Certificate).map(field),
    ))
}

/// Changes the rows in place while the sources are the same, so that an open form keeps what was typed.
fn show_items(sources: &Sources, items: Vec<SourceItem>) {
    let shown = sources.get_items();
    if shown.iter().map(|s| s.id).eq(items.iter().map(|s| s.id)) {
        items.into_iter().enumerate().for_each(|(row, item)| shown.set_row_data(row, item));
    } else {
        sources.set_items(ModelRc::new(VecModel::from(items)));
    }
}

impl Controller {
    pub(super) fn connect_sources(self: &Rc<Self>, ui: &MainWindow) {
        let sources = ui.global::<Sources>();
        connect!(self, sources.on_set_field, |c, key, value| {
            c.form.borrow_mut().insert(key.into(), value.into())
        });
        connect!(self, sources.on_add, |c, kind| c.add_source(kind.into()));
        connect!(self, sources.on_edit, |c, id| c.edit_source(id.into()));
        connect!(self, sources.on_save, |c| c.save_source());
        connect!(self, sources.on_allow_certificate, |c| c.allow_certificate());
        connect!(self, sources.on_allow_network, |c| {
            let in_settings =
                c.ui.upgrade().is_some_and(|ui| ui.global::<Sources>().get_network_in_settings());
            platform::ask_for_local_network(in_settings);
        });
        sources.set_network_missing(!platform::may_use_local_network());
        connect!(self, sources.on_close_form, |c| c.close_form());
        connect!(self, sources.on_sync, |c, id| c.sync(id.into()));
        connect!(self, sources.on_sync_playlists, |c, id| c.sync_playlists(id.into(), false));
        connect!(self, sources.on_set_playlist_sync, |c, id, mode| c.set_playlist_sync(id.into(), mode));
        connect!(self, sources.on_remove, |c, id| c.remove_source(id.into()));
    }

    fn with_sources(&self, f: impl FnOnce(Sources)) {
        if let Some(ui) = self.ui.upgrade() {
            f(ui.global::<Sources>());
        }
    }

    pub(super) fn show_providers(&self) {
        let providers: Vec<_> = self
            .library
            .registry()
            .iter()
            .map(|p| ProviderItem {
                kind: p.kind.into(),
                name: p.name.into(),
                description: p.description.into(),
                note: p.note.into(),
                fields: fields(p, None),
            })
            .collect();
        self.with_sources(|s| s.set_providers(ModelRc::new(VecModel::from(providers))));
    }

    pub(super) fn refresh_sources(&self) {
        self.query(
            |library| {
                let sources = library.db().sources()?;
                Ok(sources.into_iter().map(|s| (library.playlist_sync(&s), s)).collect::<Vec<_>>())
            },
            |c, sources| {
                let remote = sources.iter().filter(|(_, s)| c.library.is_remote(&s.kind));
                c.set_remote(remote.map(|(_, s)| s.id).collect());
                let (syncing, playlist_syncs) = (c.syncing.borrow(), c.playlist_syncs.borrow());
                let items: Vec<_> = sources
                    .into_iter()
                    .map(|(mode, s)| {
                        let provider = c.library.registry().get(&s.kind).ok();
                        let kind = provider.map_or(s.kind.as_str(), |d| d.name).into();
                        let playlist_syncing = playlist_syncs.contains(&s.id);
                        let syncing = syncing.contains(&s.id);
                        let tracks = count(s.track_count as usize);
                        let tracks = match c.folders.problem(s.id) {
                            Some(problem) => format!("{tracks}. {problem}"),
                            None => tracks,
                        };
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
                                Some(error) => format!("{tracks}. {}", capitalized(&error)).into(),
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
                c.with_sources(|s| {
                    s.set_none(items.is_empty());
                    show_items(&s, items);
                });
            },
        );
    }

    /// Forgets what was typed. The form is for a new source again.
    fn close_form(&self) {
        self.form.borrow_mut().clear();
        self.with_sources(|s| {
            s.set_editing(0);
            s.set_edit_fields(ModelRc::default());
            s.set_error("".into());
            s.set_fingerprint("".into());
            s.set_network(NetworkStep::None);
            s.set_name("".into());
        });
        // New rows reset the text fields.
        self.show_providers();
    }

    pub fn edit_source(&self, id: i64) {
        self.query(
            move |library| {
                let sources = library.db().sources()?;
                sources.into_iter().find(|s| s.id == id).ok_or(Error::NotFound("source"))
            },
            |c, source| {
                let Ok(provider) = c.library.registry().get(&source.kind) else { return };
                c.close_form();
                c.with_sources(|s| {
                    s.set_name(source.name.into());
                    s.set_edit_fields(fields(provider, Some(&source.settings)));
                    s.set_editing(source.id as i32);
                });
                *c.form.borrow_mut() = source.settings;
            },
        );
    }

    fn add_source(&self, kind: String) {
        self.submit(
            move |library, name, settings| library.add_source(&kind, name, settings),
            |c, id| {
                c.close_form();
                c.watch_folders();
                c.sync(id);
            },
        );
    }

    fn save_source(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let id = i64::from(ui.global::<Sources>().get_editing());
        self.submit(
            move |library, name, settings| library.edit_source(id, name, settings),
            move |c, reached_anew| {
                c.close_form();
                c.watch_folders();
                if reached_anew { c.sync(id) } else { c.refresh_sources() }
            },
        );
    }

    /// The one that is shown, for what is in the form.
    fn allow_certificate(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let fingerprint = ui.global::<Sources>().get_fingerprint();
        self.form.borrow_mut().insert(CERTIFICATE.into(), fingerprint.into());
    }

    fn edits(&self, id: i64) -> bool {
        self.ui.upgrade().is_some_and(|ui| i64::from(ui.global::<Sources>().get_editing()) == id)
    }

    /// Tries what is in the form, and shows why it doesn't work.
    fn submit<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Library, &str, &Settings) -> kokum_core::Result<T> + Send + 'static,
        done: impl FnOnce(&Rc<Self>, T) + Send + 'static,
    ) {
        let settings = self.form.borrow().clone();
        let mut name = String::new();
        self.with_sources(|s| {
            name = s.get_name().into();
            s.set_working(true);
            s.set_error("".into());
            s.set_fingerprint("".into());
            s.set_network(NetworkStep::None);
        });
        let explained = self.explained_network.get();
        self.spawn(
            move |library| {
                let why = !explained
                    && !platform::may_use_local_network()
                    && settings.get("url").is_some_and(|url| in_local_network(url));
                (!why).then(|| work(library, &name, &settings))
            },
            |c, result| {
                c.with_sources(|s| s.set_working(false));
                let Some(result) = result else {
                    // Whoever refuses can still try, such as through a VPN.
                    c.explained_network.set(true);
                    return c.with_sources(|s| s.set_network(NetworkStep::Why));
                };
                match result {
                    Ok(value) => {
                        c.with_sources(|s| s.set_password_missing(false));
                        done(c, value);
                    }
                    Err(e) => c.with_sources(|s| {
                        s.set_error(sentence(&e).into());
                        if matches!(e, Error::Offline(_)) && !platform::may_use_local_network() {
                            s.set_network(NetworkStep::Missing);
                        }
                        if let Error::Certificate { fingerprint, .. } = e {
                            s.set_fingerprint(fingerprint.into());
                        }
                    }),
                }
            },
        );
    }

    pub(super) fn sync(&self, id: i64) {
        self.run_sync(id, false);
    }

    /// Something has happened in the source's folder. Perhaps it is nothing that would be shown.
    pub(super) fn sync_changes(&self, id: i64) {
        self.run_sync(id, true);
    }

    fn run_sync(&self, id: i64, only_changes: bool) {
        if !self.syncing.borrow_mut().insert(id) {
            return;
        }
        self.refresh_sources();
        self.spawn(
            move |library| library.sync(id, &mut |_| post(|c| c.refresh_sources())),
            move |c, result| {
                c.syncing.borrow_mut().remove(&id);
                c.refresh_reach();
                c.wake_copier();
                let again = c.folders.take_again(id);
                match result {
                    // Removed during the sync; `remove_source` has refreshed everything.
                    Err(Error::NotFound(_)) => return,
                    Err(e) => log::warn!("source {id} wasn't synced: {e}"),
                    Ok(report) if only_changes && report.changed + report.removed == 0 => {
                        c.refresh_sources();
                        if again {
                            c.sync_changes(id);
                        }
                        return;
                    }
                    Ok(_) => {}
                }
                c.artwork.retry_missing();
                c.library_changed();
                let current = c.showing.get();
                c.tracks_changed(current.into_iter().collect());
                if again {
                    c.sync_changes(id);
                }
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
                if c.edits(id) {
                    c.close_form();
                }
                c.watch_folders();
                c.player().remove_source(id);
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
                c.refresh_reach();
                c.refresh_copies();
            },
        );
    }
}
