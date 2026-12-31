//! The equalizer in Settings.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use kokum_player::EQ_RANGE;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use super::{Controller, post};
use crate::equalizer::{Equalizer, band_name};
use crate::playback::sound::EQUALIZER;
use crate::{EqBand, Equalizer as Interface, MainWindow};

#[derive(Default)]
pub(super) struct EqualizerState {
    settings: RefCell<Equalizer>,
    /// Waits until the sliders rest.
    timer: slint::Timer,
}

impl Controller {
    pub(super) fn connect_equalizer(self: &Rc<Self>, ui: &MainWindow) {
        let equalizer = ui.global::<Interface>();
        let presets: Vec<SharedString> = Equalizer::titles().map(Into::into).collect();
        equalizer.set_presets(ModelRc::new(VecModel::from(presets)));
        equalizer.set_range(EQ_RANGE);
        connect!(self, equalizer.on_switch, |c, on| c.switch_equalizer(on));
        connect!(self, equalizer.on_choose, |c, row| c.choose_preset(row as usize));
        connect!(self, equalizer.on_set_band, |c, band, gain| {
            let changed = c.equalizer.settings.borrow_mut().set_band(band as usize, gain);
            if changed {
                c.equalizer_changed();
            }
        });
    }

    pub(super) fn restore_equalizer(&self) {
        self.equalizer.settings.replace(Equalizer::read(self.saved(EQUALIZER).as_deref()));
        self.apply_equalizer();
    }

    pub fn switch_equalizer(&self, on: bool) {
        self.equalizer.settings.borrow_mut().on = on;
        self.equalizer_changed();
    }

    pub fn choose_preset(&self, row: usize) {
        self.equalizer.settings.borrow_mut().choose(row);
        self.equalizer_changed();
    }

    fn equalizer_changed(&self) {
        self.apply_equalizer();
        self.equalizer.timer.start(slint::TimerMode::SingleShot, Duration::from_secs(1), || {
            post(|c| c.save(vec![(EQUALIZER, c.equalizer.settings.borrow().write())]));
        });
    }

    /// What isn't saved yet.
    pub(super) fn unsaved_equalizer(&self) -> Option<(&'static str, String)> {
        let waits = self.equalizer.timer.running();
        waits.then(|| (EQUALIZER, self.equalizer.settings.borrow().write()))
    }

    fn apply_equalizer(&self) {
        let settings = self.equalizer.settings.borrow();
        self.player().set_equalizer(settings.gains());
        let Some(ui) = self.ui.upgrade() else { return };
        let equalizer = ui.global::<Interface>();
        equalizer.set_on(settings.on);
        equalizer.set_preset(settings.row() as i32);
        let bands = settings.shown().into_iter().enumerate();
        let bands: Vec<_> = bands.map(|(i, gain)| EqBand { name: band_name(i).into(), gain }).collect();
        let shown = equalizer.get_bands();
        // A slider that is being moved must stay the same one.
        if shown.row_count() == bands.len() {
            for (row, band) in bands.into_iter().enumerate() {
                shown.set_row_data(row, band);
            }
        } else {
            equalizer.set_bands(ModelRc::new(VecModel::from(bands)));
        }
    }
}
