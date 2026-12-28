//! The page with what was heard.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use kokum_core::stats::{Period, Stats as Heard, Top};
use kokum_core::{Group, TrackQuery};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use super::Controller;
use crate::latest::Latest;
use crate::model::{ItemModel, Rows};
use crate::stats;
use crate::{MainWindow, Stats, StatsBar, StatsPeriod, StatsTile, StatsTop};

/// Rows of each list.
const MOST: u32 = 10;

#[derive(Default)]
pub(super) struct StatsState {
    /// Until something else is chosen, it is this month, whichever that is.
    period: Cell<Option<Period>>,
    shown: RefCell<Option<Heard>>,
    asked: Latest,
}

/// How long the bar of each is, next to the first one.
fn shares(plays: &[u32]) -> Vec<f32> {
    let most = plays.first().copied().unwrap_or(0).max(1);
    plays.iter().map(|n| *n as f32 / most as f32).collect()
}

fn list<T>(title: &str, top: Top<T>, rows: fn(Vec<T>) -> Rows, c: &Controller) -> StatsTop {
    let (things, plays): (Vec<T>, Vec<u32>) = top.into_iter().unzip();
    StatsTop {
        title: title.into(),
        shares: ModelRc::new(VecModel::from(shares(&plays))),
        notes: ModelRc::new(VecModel::from_iter(plays.iter().map(|n| SharedString::from(stats::plays(*n))))),
        items: ItemModel::new(rows(things), &c.artwork).into(),
    }
}

impl Controller {
    pub(super) fn connect_stats(self: &Rc<Self>, ui: &MainWindow) {
        let page = ui.global::<Stats>();
        connect!(self, page.on_choose, |c, period| c.choose_period(period));
        connect!(self, page.on_step, |c, by| c.step_period(by));
        connect!(self, page.on_open, |c, list, row| c.open_top(list, row as usize));
    }

    pub fn choose_period(&self, period: StatsPeriod) {
        let now = self.stats.shown.borrow().as_ref().map(|s| s.now);
        self.stats.period.set(match period {
            StatsPeriod::Month => None,
            StatsPeriod::Year => now.map(|now| Period::Year(now.year)),
            StatsPeriod::Always => Some(Period::Always),
        });
        self.refresh_stats();
    }

    fn step_period(&self, by: i32) {
        let to = self.stats.shown.borrow().as_ref().and_then(|s| {
            let (first, _) = s.since?;
            if by < 0 { s.period.before(first) } else { s.period.after(s.now) }
        });
        if to.is_some() {
            self.stats.period.set(to);
            self.refresh_stats();
        }
    }

    pub(super) fn refresh_stats(&self) {
        let ticket = self.stats.asked.next();
        let period = self.stats.period.get();
        self.query(
            move |library| library.db().stats(period, kokum_core::now(), MOST),
            move |c, heard| {
                if c.stats.asked.is(ticket) {
                    c.show_stats(&heard);
                    *c.stats.shown.borrow_mut() = Some(heard);
                }
            },
        );
    }

    fn show_stats(&self, heard: &Heard) {
        let Some(ui) = self.ui.upgrade() else { return };
        let page = ui.global::<Stats>();
        page.set_period(match heard.period {
            Period::Month(_) => StatsPeriod::Month,
            Period::Year(_) => StatsPeriod::Year,
            Period::Always => StatsPeriod::Always,
        });
        page.set_title(stats::title(heard.period).into());
        let first = heard.since.map(|(month, _)| month);
        page.set_can_go_back(first.and_then(|first| heard.period.before(first)).is_some());
        page.set_can_go_on(heard.period.after(heard.now).is_some());

        let tile = |value: String, caption: &str| StatsTile { value: value.into(), caption: caption.into() };
        page.set_tiles(ModelRc::new(VecModel::from(vec![
            tile(stats::number(heard.plays.into()), "Plays"),
            tile(stats::hours(heard.heard_ms), "Time"),
            tile(stats::number(heard.tracks.into()), "Tracks"),
            tile(stats::number(heard.artists.into()), "Artists"),
        ])));

        let peak = stats::peak(&heard.chart);
        let highest = peak.map_or(1, |(_, n)| n) as f32;
        let bar = |&(span, n): &_| StatsBar {
            share: n as f32 / highest,
            label: stats::label(span).into(),
            note: stats::bar_note(span, n).into(),
        };
        page.set_bars(ModelRc::new(VecModel::from_iter(heard.chart.iter().map(bar))));
        page.set_chart_title(stats::chart_title(&heard.chart).into());
        let peak = peak.map(|(span, n)| stats::peak_note(span, n));
        page.set_peak(peak.unwrap_or_default().into());

        let rows =
            [heard.top_artists.len(), heard.top_albums.len(), heard.top_tracks.len(), heard.top_genres.len()];
        page.set_rows(rows.into_iter().max().unwrap_or(0) as i32);
        page.set_tops(ModelRc::new(VecModel::from(vec![
            list("Artists", heard.top_artists.clone(), Rows::Groups, self),
            list("Albums", heard.top_albums.clone(), Rows::Groups, self),
            list("Tracks", heard.top_tracks.clone(), Rows::Tracks, self),
            list("Genres", heard.top_genres.clone(), Rows::Groups, self),
        ])));
        page.set_note(stats::note(heard).into());
        page.set_empty(heard.plays == 0);
        page.set_ready(true);
    }

    /// Plays a track, and shows the page of anything else. The lists are in the page's order.
    fn open_top(&self, list: i32, row: usize) {
        let shown = self.stats.shown.borrow().clone();
        let Some(heard) = shown else { return };
        let group = |top: Top<Group>| top.into_iter().nth(row).map(|(group, _)| group);
        match list {
            0 => group(heard.top_artists).into_iter().for_each(|artist| self.open_artist(artist)),
            1 => group(heard.top_albums).into_iter().for_each(|album| self.show_album(album)),
            2 => {
                let tracks = heard.top_tracks.into_iter().map(|(track, _)| track).collect();
                self.play_from(tracks, row, false);
            }
            _ => group(heard.top_genres)
                .into_iter()
                .for_each(|genre| self.show_page(&genre.name.clone(), TrackQuery::Genre(genre.name))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bars_are_measured_by_the_first() {
        assert_eq!(shares(&[8, 4, 2]), [1.0, 0.5, 0.25]);
        assert!(shares(&[]).is_empty());
    }
}
