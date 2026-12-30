//! One screen, from when Android makes it until it takes it away. Whatever may be slow runs elsewhere and
//! comes back with [`Screen::on`].

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use kokum_core::db::Db;
use kokum_core::{Group, GroupBy, Library, LibraryTrack, Settings, TrackQuery};
use slint::android::AndroidApp;
use slint::{ComponentHandle, Image, ModelRc, Weak};

use crate::art::{self, Artwork};
use crate::permission;
use crate::rows::{Rows, time, track_item};
use crate::session::{self, Session, State};
use crate::{Item, Phone};

thread_local! {
    static SCREEN: RefCell<Option<Rc<Screen>>> = const { RefCell::new(None) };
}

pub struct Screen {
    phone: Phone,
    session: &'static Session,
    app: AndroidApp,
    artwork: Rc<Artwork>,
    tracks: RefCell<Rc<Rows<LibraryTrack>>>,
    album: RefCell<Rc<Rows<LibraryTrack>>>,
    albums: RefCell<Rc<Rows<Group>>>,
    /// What was typed last: an older search may end later.
    search: Cell<u32>,
    /// The current track, whose cover is there or on its way.
    shown: Cell<Option<i64>>,
}

impl Screen {
    /// Runs until the screen is gone.
    pub fn run(phone: Phone, session: &'static Session, app: AndroidApp) -> Result<(), slint::PlatformError> {
        let weak = phone.as_weak();
        let ready = weak.clone();
        let artwork = Artwork::new(&session.library, session.covers.clone(), move |key, outcome| {
            Self::on(&ready, move |screen| {
                screen.artwork.store(key.clone(), outcome);
                screen.tracks.borrow().cover_came(&key);
                screen.album.borrow().cover_came(&key);
                screen.albums.borrow().cover_came(&key);
            });
        });
        let artwork = Rc::new(artwork);
        let screen = Rc::new(Self {
            tracks: RefCell::new(Rows::new(Vec::new(), 1, &artwork)),
            album: RefCell::new(Rows::new(Vec::new(), 1, &artwork)),
            albums: RefCell::new(Rows::new(Vec::new(), 1, &artwork)),
            artwork,
            phone,
            session,
            app,
            search: Cell::default(),
            shown: Cell::default(),
        });
        SCREEN.set(Some(screen.clone()));
        screen.connect();
        screen.begin();
        session::listen(move |state| Self::on(&weak, move |screen| screen.show(&state)));
        let result = screen.phone.run();
        SCREEN.set(None);
        result
    }

    /// Runs this on the screen's thread, if the screen is still there.
    fn on(phone: &Weak<Phone>, act: impl FnOnce(&Rc<Self>) + Send + 'static) {
        let _ = phone.upgrade_in_event_loop(move |_| {
            if let Some(screen) = SCREEN.with_borrow(Clone::clone) {
                act(&screen);
            }
        });
    }

    /// Asks the library on another thread.
    fn ask<T: Send + 'static>(
        &self,
        question: impl FnOnce(&Db) -> kokum_core::Result<T> + Send + 'static,
        act: impl FnOnce(&Rc<Self>, T) + Send + 'static,
    ) {
        let (phone, library) = (self.phone.as_weak(), self.session.library.clone());
        std::thread::spawn(move || {
            let answer = question(&library.db());
            match answer {
                Ok(answer) => Self::on(&phone, move |screen| act(screen, answer)),
                Err(e) => log::warn!("the library: {e}"),
            }
        });
    }

    fn connect(self: &Rc<Self>) {
        // The screen owns the phone, so what the phone keeps must not own the screen.
        macro_rules! with {
            (|$screen:ident $(, $value:ident)*| $act:expr) => {{
                let weak = Rc::downgrade(self);
                move |$($value),*| {
                    if let Some($screen) = weak.upgrade() {
                        $act;
                    }
                }
            }};
        }
        let phone = &self.phone;
        phone.on_sign_in(with!(|s, kind, url, user, password| {
            let settings = [("url", url), ("username", user), ("password", password)];
            s.sign_in(kind.into(), settings.map(|(key, value)| (key.into(), value.into())).into());
        }));
        phone.on_sign_out(with!(|s| s.sign_out()));
        phone.on_search(with!(|s, text| s.find(&text)));
        phone.on_columns_changed(with!(|s| s.lay_out_albums()));
        phone.on_open_album(with!(|s, place| s.open_album(place as usize)));
        phone.on_play(with!(|s, row, in_album| {
            let rows = if in_album { &s.album } else { &s.tracks };
            s.session.player.play(rows.borrow().entries.clone(), row as usize);
        }));
        phone.on_toggle(with!(|s| s.session.player.toggle()));
        phone.on_next(with!(|s| s.session.player.next()));
        phone.on_previous(with!(|s| s.session.player.previous()));
        phone.on_seek(with!(|s, to| {
            let length = f64::from(s.phone.get_length_ms());
            s.session.player.seek((f64::from(to) * length) as u64);
        }));
        phone.on_leave(|| {
            let _ = slint::quit_event_loop();
        });
    }

    fn begin(&self) {
        let sources = self.session.library.db().sources().unwrap_or_default();
        self.phone.set_signed_in(!sources.is_empty());
        if let Some(source) = sources.first() {
            self.reload();
            if source.synced_at.is_none() {
                sync(self.phone.as_weak(), self.session, source.id);
            }
        }
    }

    fn reload(&self) {
        self.find("");
        self.ask(
            |db| db.groups(GroupBy::Album),
            |screen, albums| {
                screen.albums.replace(Rows::new(albums, 1, &screen.artwork));
                screen.lay_out_albums();
            },
        );
    }

    fn find(&self, text: &str) {
        self.search.set(self.search.get() + 1);
        let (number, text) = (self.search.get(), text.trim().to_owned());
        let query = if text.is_empty() { TrackQuery::All } else { TrackQuery::Search(text) };
        self.ask(
            move |db| db.tracks(&query, None),
            move |screen, tracks| {
                if screen.search.get() == number {
                    screen.phone.set_found(tracks.len() as i32);
                    let rows = Rows::new(tracks, 1, &screen.artwork);
                    screen.phone.set_tracks(ModelRc::from(rows.clone()));
                    screen.tracks.replace(rows);
                }
            },
        );
    }

    fn lay_out_albums(&self) {
        let albums = self.albums.borrow().entries.clone();
        let rows = Rows::new(albums, self.phone.get_columns() as usize, &self.artwork);
        self.phone.set_albums(ModelRc::from(rows.clone()));
        self.albums.replace(rows);
    }

    fn open_album(&self, place: usize) {
        let albums = self.albums.borrow().clone();
        let Some(album) = albums.entries.get(place) else { return };
        let query = TrackQuery::Album { name: album.name.clone(), artist: album.artist.clone() };
        let item = Item { title: (&album.name).into(), ..Item::default() };
        self.ask(
            move |db| db.tracks(&query, None),
            |screen, tracks| {
                let rows = Rows::new(tracks, 1, &screen.artwork);
                screen.phone.set_album_tracks(ModelRc::from(rows.clone()));
                screen.album.replace(rows);
            },
        );
        self.phone.set_album(item);
    }

    fn sign_in(&self, kind: String, settings: Settings) {
        self.phone.set_connecting(true);
        self.phone.set_connect_message("".into());
        let (phone, session, app) = (self.phone.as_weak(), self.session, self.app.clone());
        std::thread::spawn(move || {
            permission::wait_for_local_network(&app);
            match session.library.add_source(&kind, "", &settings) {
                Ok(id) => {
                    Self::on(&phone, |screen| {
                        screen.phone.set_connecting(false);
                        screen.phone.set_signed_in(true);
                    });
                    sync(phone, session, id);
                }
                Err(e) => Self::on(&phone, move |screen| {
                    screen.phone.set_connecting(false);
                    screen.phone.set_connect_message(e.to_string().into());
                }),
            }
        });
    }

    /// Forgets the server and its password.
    fn sign_out(&self) {
        let (phone, session) = (self.phone.as_weak(), self.session);
        std::thread::spawn(move || {
            if let Err(e) = remove_sources(session) {
                log::warn!("signing out: {e}");
            }
            session::change(|state| *state = State::default());
            Self::on(&phone, |screen| {
                screen.phone.set_signed_in(false);
                screen.reload();
            });
        });
    }

    fn show(&self, state: &State) {
        let phone = &self.phone;
        phone.set_playing(state.playing);
        phone.set_status((&state.status).into());
        phone.set_length_ms(state.duration_ms as f32);
        phone.set_position(state.ms as f32 / state.duration_ms.max(1) as f32);
        phone.set_elapsed(time(state.ms).into());
        let id = state.track.as_ref().map(|t| t.id);
        if self.shown.replace(id) == id {
            return;
        }
        let Some(track) = state.track.clone() else {
            phone.set_current(Item::default());
            return;
        };
        let mut item = track_item(&track);
        if let Some(cover) = self.artwork.thumb(&track) {
            item.art = cover;
            item.has_art = true;
        }
        phone.set_current(item);
        let (phone, session) = (phone.as_weak(), self.session);
        std::thread::spawn(move || {
            let Some(cover) = art::cover(&session.library, &session.covers, &track) else { return };
            Self::on(&phone, move |screen| {
                if screen.shown.get() == Some(track.id) {
                    let art = Image::from_rgba8(cover.image);
                    screen.phone.set_current(Item { art, has_art: true, ..screen.phone.get_current() });
                }
            });
        });
    }
}

fn remove_sources(session: &Session) -> kokum_core::Result<()> {
    let sources = session.library.db().sources()?;
    for source in sources {
        session.player.remove_source(source.id);
        session.library.remove_source(source.id)?;
    }
    Ok(())
}

/// The screen may be another one by the time it ends.
fn sync(phone: Weak<Phone>, session: &'static Session, source: i64) {
    std::thread::spawn(move || {
        let library: &Library = &session.library;
        let result = library.sync(source, &mut |count| {
            session::change(|state| state.status = format!("{count} tracks so far"));
        });
        session::change(|state| {
            state.status = result.as_ref().err().map(ToString::to_string).unwrap_or_default();
        });
        Screen::on(&phone, |screen| screen.reload());
    });
}
