//! What keeps the music going without a screen: PlaybackService.java, which also has the controls on the
//! lock screen. This tells it what plays, and passes its buttons on to the player.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use jni::objects::{Global, JClass, JObject, JString, JValue};
use jni::sys::jlong;
use jni::{Env, EnvUnowned, JavaVM, jni_sig, jni_str};
use kokum_app::phone::{self, Notice};
use kokum_core::{LibraryTrack, locked};
use kokum_player::Event;
use slint::android::AndroidApp;

use crate::session::{self, Session};

const SERVICE: &str = "io.github.ninjakasav.kokum.trial.PlaybackService";
/// Android moves the position on by itself; it is only told when that has gone wrong.
const TOLERANCE_MS: u64 = 1500;
/// For the service to come up.
const PATIENCE: Duration = Duration::from_secs(5);

type Object = Global<JObject<'static>>;

/// What plays, as far as the service has to know.
#[derive(Debug, Clone, Default)]
pub struct State {
    track: Option<LibraryTrack>,
    playing: bool,
    ms: u64,
    duration_ms: u64,
    /// The file with the track's cover, once it is there.
    cover: Option<PathBuf>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

#[derive(Default)]
struct Background {
    /// The app's context, which outlives its screens.
    context: Option<Object>,
    asked: Option<Instant>,
    service: Option<Object>,
    told: Option<Told>,
}

/// What the service knows.
#[derive(Debug, Clone)]
struct Told {
    state: State,
    at: Instant,
}

static BACKGROUND: Mutex<Option<Background>> = Mutex::new(None);

fn with<T>(act: impl FnOnce(&mut Background) -> T) -> T {
    act(locked(&BACKGROUND).get_or_insert_default())
}

impl Told {
    /// Whether `now` is what the service expects at this moment.
    fn covers(&self, now: &State, at: Instant) -> bool {
        let before = &self.state;
        let passed = if before.playing { (at - self.at).as_millis() as u64 } else { 0 };
        before.track.as_ref().map(|t| t.id) == now.track.as_ref().map(|t| t.id)
            && before.playing == now.playing
            && before.cover == now.cover
            && before.duration_ms.abs_diff(now.duration_ms) < TOLERANCE_MS
            && (before.ms + passed).abs_diff(now.ms) < TOLERANCE_MS
    }
}

enum Step {
    Nothing,
    Start,
    Update,
}

/// What to do about a new state.
fn step(background: &Background, state: &State, at: Instant) -> Step {
    if background.service.is_some() {
        let known = background.told.as_ref().is_some_and(|told| told.covers(state, at));
        return if known { Step::Nothing } else { Step::Update };
    }
    let coming = background.asked.is_some_and(|asked| at - asked < PATIENCE);
    if state.playing && !coming { Step::Start } else { Step::Nothing }
}

/// Call this with every screen; the first one counts.
pub fn begin(app: &AndroidApp) {
    let context = in_java(|env| {
        // SAFETY: the activity is a global reference that `app` keeps.
        let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr().cast()) };
        let method = jni_str!("getApplicationContext");
        let context =
            env.call_method(&activity, method, jni_sig!("()Landroid/content/Context;"), &[])?.l()?;
        env.new_global_ref(context)
    });
    if let Some(context) = context {
        with(|b| {
            b.context.get_or_insert(context);
        });
    }
}

/// Passes on what matters in the notification and on the lock screen.
pub fn follow(notice: &Notice) {
    let Notice::Player(event) = notice else { return };
    match event {
        Event::Started(track) => begins(track, true, 0),
        Event::Restored { track, ms } => begins(track, false, *ms),
        Event::Position { ms, duration_ms } => {
            change(|state| (state.ms, state.duration_ms) = (*ms, *duration_ms));
        }
        Event::Paused(paused) => change(|state| state.playing = !paused),
        Event::Stopped => change(|state| (state.playing, state.ms) = (false, 0)),
        _ => {}
    }
}

fn begins(track: &LibraryTrack, playing: bool, ms: u64) {
    change(|state| {
        let same = state.track.as_ref().is_some_and(|t| t.id == track.id);
        let cover = state.cover.take().filter(|_| same);
        *state = State { track: Some(track.clone()), playing, ms, duration_ms: track.duration_ms, cover };
    });
    let track = track.clone();
    std::thread::spawn(move || {
        let Some(session) = session::current() else { return };
        let cover = phone::cover_file(session.playback.library(), &session.covers, &track);
        change(|state| {
            if state.track.as_ref().is_some_and(|t| t.id == track.id) {
                state.cover = cover;
            }
        });
    });
}

fn change(how: impl FnOnce(&mut State)) {
    let state = {
        let mut state = locked(&STATE);
        let state = state.get_or_insert_default();
        how(state);
        state.clone()
    };
    tell(&state);
}

/// Starts the service once something plays, and keeps it up to date.
fn tell(state: &State) {
    let now = Instant::now();
    // Java may call back at once, so nothing is locked while it is called.
    let (step, object) = with(|b| {
        let step = step(b, state, now);
        let object = match step {
            Step::Nothing => return (step, None),
            Step::Start => {
                b.asked = Some(now);
                &b.context
            }
            Step::Update => {
                b.told = Some(Told { state: state.clone(), at: now });
                &b.service
            }
        };
        (step, object.as_ref().and_then(|object| in_java(|env| env.new_global_ref(object))))
    });
    let Some(object) = object else { return };
    match step {
        Step::Nothing => {}
        Step::Start => drop(in_java(|env| start(env, &object))),
        Step::Update => drop(in_java(|env| update(env, &object, state))),
    }
}

fn start(env: &mut Env, context: &Object) -> jni::errors::Result<()> {
    let intent = env.new_object(jni_str!("android/content/Intent"), jni_sig!("()V"), &[])?;
    let name = JObject::from(JString::from_str(env, SERVICE)?);
    env.call_method(
        &intent,
        jni_str!("setClassName"),
        jni_sig!("(Landroid/content/Context;Ljava/lang/String;)Landroid/content/Intent;"),
        &[JValue::Object(context.as_ref()), JValue::Object(&name)],
    )?;
    env.call_method(
        context,
        jni_str!("startForegroundService"),
        jni_sig!("(Landroid/content/Intent;)Landroid/content/ComponentName;"),
        &[JValue::Object(&intent)],
    )?;
    Ok(())
}

fn update(env: &mut Env, service: &Object, state: &State) -> jni::errors::Result<()> {
    let track = state.track.clone().unwrap_or_default();
    let cover = state.cover.as_ref().and_then(|path| path.to_str()).unwrap_or_default();
    let mut text = |text: &str| JString::from_str(env, text).map(JObject::from);
    let texts = [text(&track.title)?, text(&track.artist)?, text(&track.album)?, text(cover)?];
    let [title, artist, album, cover] = &texts;
    env.call_method(
        service,
        jni_str!("update"),
        jni_sig!("(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;JJZ)V"),
        &[
            JValue::Object(title),
            JValue::Object(artist),
            JValue::Object(album),
            JValue::Object(cover),
            JValue::Long(state.duration_ms as jlong),
            JValue::Long(state.ms as jlong),
            JValue::Bool(state.playing),
        ],
    )?;
    Ok(())
}

/// One of the app's own classes, which threads made by Rust don't find by themselves. After [`begin`].
pub fn own_class<'a>(env: &mut Env<'a>, name: &str) -> jni::errors::Result<JClass<'a>> {
    let context = with(|b| b.context.as_ref().map(|context| env.new_local_ref(context)));
    let context = context.ok_or(jni::errors::Error::NullPtr("no context yet"))??;
    let loader = env
        .call_method(&context, jni_str!("getClassLoader"), jni_sig!("()Ljava/lang/ClassLoader;"), &[])?
        .l()?;
    let name = JObject::from(JString::from_str(env, name)?);
    let class = env
        .call_method(
            &loader,
            jni_str!("loadClass"),
            jni_sig!("(Ljava/lang/String;)Ljava/lang/Class;"),
            &[JValue::Object(&name)],
        )?
        .l()?;
    env.cast_local::<JClass>(class)
}

/// `None` if it failed, which the log then says.
pub fn in_java<T>(act: impl FnOnce(&mut Env) -> jni::errors::Result<T>) -> Option<T> {
    let result = JavaVM::singleton().and_then(|vm| {
        vm.attach_current_thread(|env: &mut Env| {
            let result = act(env);
            if env.exception_check() {
                env.exception_describe();
                env.exception_clear();
            }
            result
        })
    });
    result.inspect_err(|e| log::warn!("Java: {e}")).ok()
}

fn player(act: impl FnOnce(&Session)) {
    if let Some(session) = session::current() {
        act(session);
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_ninjakasav_kokum_trial_PlaybackService_created<'a>(
    mut env: EnvUnowned<'a>,
    _: JObject<'a>,
    service: JObject<'a>,
) {
    let service =
        env.with_env(|env| env.new_global_ref(service)).resolve::<jni::errors::LogErrorAndDefault>();
    log::info!("the playback service is there");
    with(|b| {
        b.service = Some(service);
        b.told = None;
    });
    change(|_| {});
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_ninjakasav_kokum_trial_PlaybackService_destroyed(
    _: EnvUnowned,
    _: JObject,
) {
    log::info!("the playback service is gone");
    with(|b| {
        b.service = None;
        b.asked = None;
    });
    // Not without the service: Android would stop it at some point.
    player(|s| s.playback.player().set_paused(true));
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_ninjakasav_kokum_trial_PlaybackService_play(_: EnvUnowned, _: JObject) {
    player(|s| s.playback.player().set_paused(false));
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_ninjakasav_kokum_trial_PlaybackService_pause(_: EnvUnowned, _: JObject) {
    player(|s| s.playback.player().set_paused(true));
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_ninjakasav_kokum_trial_PlaybackService_next(_: EnvUnowned, _: JObject) {
    player(|s| s.playback.player().next());
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_ninjakasav_kokum_trial_PlaybackService_previous(_: EnvUnowned, _: JObject) {
    player(|s| s.playback.player().previous());
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_ninjakasav_kokum_trial_PlaybackService_seek(
    _: EnvUnowned,
    _: JObject,
    ms: jlong,
) {
    player(|s| s.playback.player().seek(ms.max(0) as u64));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(id: i64, ms: u64, playing: bool) -> State {
        let track = LibraryTrack { id, ..Default::default() };
        State { track: Some(track), ms, playing, ..State::default() }
    }

    fn after(seconds: u64, then: &State, now: &State) -> bool {
        let at = Instant::now();
        Told { state: then.clone(), at }.covers(now, at + Duration::from_secs(seconds))
    }

    #[test]
    fn android_is_told_only_what_it_cannot_know() {
        let playing = state(1, 10_000, true);
        assert!(after(5, &playing, &state(1, 15_200, true)));
        assert!(!after(5, &playing, &state(1, 60_000, true)), "sought");
        assert!(!after(5, &playing, &state(1, 15_000, false)), "paused");
        assert!(!after(5, &playing, &state(2, 15_000, true)), "another track");
        let paused = state(1, 10_000, false);
        assert!(after(60, &paused, &paused));
    }

    #[test]
    fn the_service_starts_once_something_plays() {
        let now = Instant::now();
        let mut background = Background::default();
        assert!(matches!(step(&background, &state(1, 0, false), now), Step::Nothing));
        assert!(matches!(step(&background, &state(1, 0, true), now), Step::Start));
        background.asked = Some(now);
        assert!(matches!(step(&background, &state(1, 0, true), now), Step::Nothing), "it is on its way");
        assert!(matches!(step(&background, &state(1, 0, true), now + PATIENCE), Step::Start));
    }
}
