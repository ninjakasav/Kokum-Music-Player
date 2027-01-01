//! Adding, changing and removing sources. Their secrets are in the keychain, the rest is in the database.

use std::path::PathBuf;
use std::sync::Arc;

use super::Library;
use crate::db::Source;
use crate::provider::*;
use crate::{Error, PlaylistSync, Result, locked};

/// Tracks that are looked for when a source gets another address. Some may have been deleted.
const SAMPLE: usize = 5;

/// A source whose settings are complete, but which nobody has contacted yet.
struct Prepared {
    name: String,
    provider: Arc<dyn LibraryProvider>,
    public: Settings,
    secrets: Settings,
}

impl Library {
    /// Checks that the source works, then saves it. It is empty until [`sync`](Self::sync).
    pub fn add_source(&self, kind: &str, name: &str, settings: &Settings) -> Result<i64> {
        let new = self.prepare(kind, name, settings)?;
        new.provider.check()?;
        let id = self.db().add_source(kind, &new.name, &new.public)?;
        if let Err(e) = self.store_secrets(id, &new.secrets) {
            self.remove_source(id)?;
            return Err(e);
        }
        locked(&self.providers).insert(id, new.provider);
        Ok(id)
    }

    /// Gives a source another name or other settings, once they work. Empty secrets stay as they are.
    /// Returns whether it is reached in another way now, and should be synced.
    pub fn edit_source(&self, id: i64, name: &str, settings: &Settings) -> Result<bool> {
        // A sync goes on with the old settings, and would mix the two.
        if locked(&self.playlist_syncs).contains_key(&id) || !locked(&self.syncing).insert(id) {
            return Err(Error::Busy);
        }
        let result = self.change_source(id, name, settings);
        locked(&self.syncing).remove(&id);
        result
    }

    fn change_source(&self, id: i64, name: &str, settings: &Settings) -> Result<bool> {
        let source = self.source(id)?;
        let mut all = self.saved_secrets(&source)?;
        let typed = settings.iter().filter(|(_, value)| !value.is_empty());
        all.extend(typed.map(|(key, value)| (key.clone(), value.clone())));
        let mut new = self.prepare(&source.kind, name, &all)?;
        new.secrets.retain(|key, _| settings.get(key).is_some_and(|value| !value.is_empty()));

        // After a failure, the user may want to know whether it works now, or to allow a new certificate.
        let same = new.public == source.settings && new.secrets.is_empty();
        if same && source.error.is_none() {
            self.db().edit_source(id, &new.name, &new.public)?;
            return Ok(false);
        }
        new.provider.check()?;
        if new.public != source.settings {
            self.check_same_library(&source, &*new.provider)?;
        }
        let old = self.saved_secrets(&source)?;
        self.store_secrets(id, &new.secrets)?;
        if let Err(e) = self.db().edit_source(id, &new.name, &new.public) {
            self.restore_secrets(id, &new.secrets, &old);
            return Err(e);
        }
        locked(&self.providers).insert(id, new.provider);
        Ok(true)
    }

    /// With another server, user or folder, the next sync would take everything that isn't there for
    /// deleted: tracks with their favorites and plays, and playlists.
    fn check_same_library(&self, source: &Source, new: &dyn LibraryProvider) -> Result<()> {
        let tracks = self.db().some_tracks(source.id, SAMPLE)?;
        let mut found = tracks.is_empty();
        for track in &tracks {
            found = found || new.has_track(track)?;
        }
        if !found {
            return Err(Error::Settings(
                "The tracks of this source aren't there. For other music, add a new source".into(),
            ));
        }
        if self.playlist_sync(source) == PlaylistSync::Off {
            return Ok(());
        }
        let known = self.db().source_playlists(source.id)?;
        // Those of other users can be there for everyone, so they say little.
        let own = known.iter().any(|p| !p.1);
        let known: Vec<_> = known.into_iter().filter(|p| !own || !p.1).collect();
        if known.is_empty() {
            return Ok(());
        }
        let there = new.playlists()?;
        if there.iter().any(|p| known.contains(&(p.remote_id.clone(), p.read_only))) {
            return Ok(());
        }
        Err(Error::Settings(
            "The playlists of this source aren't there. For another user, add a new source, or turn off \
             \u{201c}Sync playlists\u{201d} first"
                .into(),
        ))
    }

    /// Removes a source and its tracks from Kokum. The music itself isn't touched.
    pub fn remove_source(&self, id: i64) -> Result<()> {
        let source = self.source(id)?;
        self.db().remove_source(id)?;
        self.db().update_artists()?;
        locked(&self.providers).remove(&id);
        locked(&self.away).remove(&id);
        self.drop_copies_of_removed_sources()?;
        if let Ok(descriptor) = self.registry.get(&source.kind) {
            for field in descriptor.secrets() {
                if let Err(e) = self.secrets.delete(&secret_key(id, field.key)) {
                    log::warn!("couldn't delete a secret of source {id}: {e}");
                }
            }
        }
        Ok(())
    }

    /// The folders where the system reports changes, by source.
    pub fn watched_folders(&self) -> Result<Vec<(i64, PathBuf)>> {
        let mut folders = Vec::new();
        for source in self.sources_without_secrets()? {
            // One that can't be used says so when it is synced.
            if let Some(folder) = self.provider(source.id).ok().and_then(|p| p.watch()) {
                folders.push((source.id, folder));
            }
        }
        Ok(folders)
    }

    /// The others would have to ask the keychain.
    fn sources_without_secrets(&self) -> Result<Vec<Source>> {
        let mut sources = self.db().sources()?;
        sources.retain(|s| self.registry.get(&s.kind).is_ok_and(|d| d.secrets().next().is_none()));
        Ok(sources)
    }

    pub(super) fn source(&self, id: i64) -> Result<Source> {
        let sources = self.db().sources()?;
        sources.into_iter().find(|s| s.id == id).ok_or(Error::NotFound("source"))
    }

    pub(super) fn provider(&self, id: i64) -> Result<Arc<dyn LibraryProvider>> {
        if let Some(provider) = locked(&self.providers).get(&id) {
            return Ok(provider.clone());
        }
        let source = self.source(id)?;
        let descriptor = self.registry.get(&source.kind)?;
        let secrets = self.saved_secrets(&source)?;
        if let Some(field) = descriptor.secrets().find(|f| f.required && !secrets.contains_key(f.key)) {
            return Err(Error::Auth(format!("{} is missing from the keychain", field.label)));
        }
        let mut settings = source.settings;
        settings.extend(secrets);
        let provider = (descriptor.build)(&settings)?;
        Ok(locked(&self.providers).entry(id).or_insert(provider).clone())
    }

    /// The first source that can't be used until its password is entered again.
    pub fn source_without_password(&self) -> Result<Option<i64>> {
        for source in self.db().sources()? {
            let secrets = self.saved_secrets(&source)?;
            let mut needed = self.registry.get(&source.kind)?.secrets().filter(|f| f.required);
            if needed.any(|f| !secrets.contains_key(f.key)) {
                return Ok(Some(source.id));
            }
        }
        Ok(None)
    }

    fn prepare(&self, kind: &str, name: &str, settings: &Settings) -> Result<Prepared> {
        let descriptor = self.registry.get(kind)?;
        let settings = descriptor.clean(settings)?;
        let provider = (descriptor.build)(&settings)?;
        let name = if name.trim().is_empty() { descriptor.name } else { name.trim() };
        let (secrets, public) =
            settings.into_iter().partition(|(key, _)| descriptor.secrets().any(|f| f.key == key));
        Ok(Prepared { name: name.into(), provider, public, secrets })
    }

    fn saved_secrets(&self, source: &Source) -> Result<Settings> {
        let mut secrets = Settings::new();
        for field in self.registry.get(&source.kind)?.secrets() {
            if let Some(value) = self.secrets.get(&secret_key(source.id, field.key))? {
                secrets.insert(field.key.into(), value);
            }
        }
        Ok(secrets)
    }

    /// Saves all of them, or leaves everything as it was.
    fn store_secrets(&self, id: i64, secrets: &Settings) -> Result<()> {
        let mut old = Settings::new();
        for key in secrets.keys() {
            if let Some(value) = self.secrets.get(&secret_key(id, key))? {
                old.insert(key.clone(), value);
            }
        }
        for (key, value) in secrets {
            if let Err(e) = self.secrets.set(&secret_key(id, key), value) {
                self.restore_secrets(id, secrets, &old);
                return Err(e);
            }
        }
        Ok(())
    }

    /// Puts the old values in place of the `changed` ones, as far as the keychain lets it.
    fn restore_secrets(&self, id: i64, changed: &Settings, old: &Settings) {
        for key in changed.keys() {
            let key_there = secret_key(id, key);
            let result = match old.get(key) {
                Some(value) => self.secrets.set(&key_there, value),
                None => self.secrets.delete(&key_there),
            };
            if let Err(e) = result {
                log::warn!("couldn't restore a secret of source {id}: {e}");
            }
        }
    }
}

fn secret_key(source_id: i64, field: &str) -> String {
    format!("source-{source_id}-{field}")
}
