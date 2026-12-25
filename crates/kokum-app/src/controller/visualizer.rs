//! The visualizer behind the player.

use std::rc::Rc;
use std::time::Instant;

use kokum_player::Levels;
use slint::winit_030::WinitWindowAccessor;
use slint::{ComponentHandle, Model};

use super::{Controller, post};
use crate::visual;
use crate::{App, MainWindow, VisualizerMode};

const VISUALIZER: &str = "visualizer";

impl Controller {
    pub(super) fn start_visualizer(self: &Rc<Self>, ui: &MainWindow) {
        let app = ui.global::<App>();
        app.set_levels(self.levels.clone().into());
        let weak = Rc::downgrade(self);
        app.on_wave(move |_, layer, width, height| {
            let path = weak.upgrade().map(|c| c.visual.borrow().wave(layer as usize, width, height));
            path.unwrap_or_default().into()
        });
        let saved = self.saved(VISUALIZER);
        self.show_visualizer(match saved.as_deref() {
            Some("off") => VisualizerMode::Off,
            Some("bars") => VisualizerMode::Bars,
            _ => VisualizerMode::Waves,
        });
    }

    fn show_visualizer(&self, mode: VisualizerMode) {
        self.with_app(|app| app.set_visualizer(mode));
        self.player.measure_levels(mode != VisualizerMode::Off);
    }

    pub fn cycle_visualizer(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        self.set_visualizer(match ui.global::<App>().get_visualizer() {
            VisualizerMode::Waves => VisualizerMode::Bars,
            VisualizerMode::Bars => VisualizerMode::Off,
            VisualizerMode::Off => VisualizerMode::Waves,
        });
    }

    pub(super) fn set_visualizer(&self, mode: VisualizerMode) {
        self.show_visualizer(mode);
        let name = match mode {
            VisualizerMode::Waves => "waves",
            VisualizerMode::Bars => "bars",
            VisualizerMode::Off => "off",
        };
        self.save(vec![(VISUALIZER, name.into())]);
    }

    pub(super) fn show_levels(&self, levels: &Levels) {
        self.visual.borrow_mut().hear(levels, Instant::now());
        if !self.visual_timer.running() {
            self.visual_timer.start(slint::TimerMode::Repeated, visual::FRAME, || post(|c| c.draw_levels()));
        }
    }

    fn draw_levels(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let moving = self.visual.borrow_mut().step(Instant::now());
        if !moving {
            self.visual_timer.stop();
        } else if self.hidden.get() || ui.window().with_winit_window(|w| w.is_minimized()) == Some(Some(true))
        {
            return;
        }
        for (i, level) in self.visual.borrow().levels().iter().enumerate() {
            self.levels.set_row_data(i, *level);
        }
        let app = ui.global::<App>();
        app.set_frame(if moving { app.get_frame() % 1_000_000 + 1 } else { 0 });
    }
}
