//! Where the music goes, and how loud its tracks are.

use std::cell::RefCell;
use std::rc::Rc;

use kokum_player::{Device, ReplayGain, Speakers};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use super::Controller;
use crate::choice::Choice;
use crate::surround::Fills;
use crate::{GainMode, MainWindow, Sound, outputs};

/// The device's name for the player, and the one to show while it isn't there.
const DEVICE: &str = "sound-device";
const DEVICE_LABEL: &str = "sound-device-label";
const GAIN: &str = "replay-gain";

#[derive(Default)]
pub(super) struct SoundState {
    /// `None` is the system's default.
    chosen: RefCell<Option<Device>>,
    devices: RefCell<Vec<Device>>,
    /// Those that the music comes from now, if that is known.
    pub(super) speakers: RefCell<Option<Speakers>>,
    pub(super) fills: RefCell<Fills>,
}

fn replay_gain(mode: GainMode) -> ReplayGain {
    match mode {
        GainMode::Track => ReplayGain::Track,
        GainMode::Album => ReplayGain::Album,
        GainMode::Off => ReplayGain::Off,
    }
}

impl Controller {
    pub(super) fn connect_sound(self: &Rc<Self>, ui: &MainWindow) {
        let sound = ui.global::<Sound>();
        connect!(self, sound.on_set_device, |c, row| c.set_device(row as usize));
        connect!(self, sound.on_set_gain, |c, mode| c.set_gain(mode));
        connect!(self, sound.on_choose_fill, |c, mode| c.set_fill(mode));
        connect!(self, sound.on_choose_fill_level, |c, row| c.set_fill_level(row as usize));
        connect!(self, sound.on_choose_fill_subwoofer, |c, on| c.set_fill_subwoofer(on));
        connect!(self, sound.on_confirm_fill, |c| c.confirm_fill());
    }

    pub(super) fn with_sound(&self, f: impl FnOnce(Sound)) {
        if let Some(ui) = self.ui.upgrade() {
            f(ui.global::<Sound>());
        }
    }

    /// Before anything is played.
    pub(super) fn restore_sound(&self) {
        let mode = GainMode::named(self.saved(GAIN).as_deref());
        self.with_sound(|sound| sound.set_gain(mode));
        self.player().set_replay_gain(replay_gain(mode));
        self.restore_fills();
        let device = self.saved(DEVICE).filter(|name| !name.is_empty()).map(|name| {
            let label = self.saved(DEVICE_LABEL).unwrap_or_else(|| name.clone());
            Device { name, label }
        });
        if device.is_some() {
            self.player().set_device(device.clone());
        }
        self.sound.chosen.replace(device);
        self.list_devices();
    }

    pub fn show_devices(&self, devices: Vec<Device>) {
        self.sound.devices.replace(devices);
        self.list_devices();
    }

    fn list_devices(&self) {
        let choices = outputs::choices(self.sound.chosen.borrow().as_ref(), &self.sound.devices.borrow());
        let names: Vec<SharedString> = choices.names.into_iter().map(Into::into).collect();
        self.with_sound(|sound| {
            sound.set_devices(ModelRc::new(VecModel::from(names)));
            sound.set_device(choices.chosen as i32);
            sound.set_missing(choices.missing);
        });
    }

    /// `row` is one of the names shown.
    fn set_device(&self, row: usize) {
        let device = match row.checked_sub(1) {
            None => None,
            Some(place) => match self.sound.devices.borrow().get(place) {
                Some(device) => Some(device.clone()),
                // The missing one, which is chosen already.
                None => return,
            },
        };
        let (name, label) = device.clone().map(|d| (d.name, d.label)).unwrap_or_default();
        self.save(vec![(DEVICE, name), (DEVICE_LABEL, label)]);
        self.player().set_device(device.clone());
        self.sound.chosen.replace(device);
        self.list_devices();
    }

    fn set_gain(&self, mode: GainMode) {
        self.with_sound(|sound| sound.set_gain(mode));
        self.player().set_replay_gain(replay_gain(mode));
        self.save(vec![(GAIN, mode.name().into())]);
    }

    /// How many tracks ReplayGain can change.
    pub(super) fn count_gains(&self) {
        self.query(
            |library| library.db().tracks_with_gain(),
            |c, count| c.with_sound(|sound| sound.set_gain_tracks(count as i32)),
        );
    }
}
