//! Moving a track to another place in a playlist or in the queue.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::time::Duration;

use kokum_core::Move;
use kokum_core::moves::moves;
use slint::platform::{PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition};

use super::{Controller, post};
use crate::TrackList;

/// Servers hear of a new order this long after the last move, because each of them may write the whole
/// list again.
const QUIET: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(super) struct Moves {
    /// The sources that have yet to hear of moves. Those that Kokum ends before are synced with the
    /// next start, as all are.
    sources: RefCell<BTreeSet<i64>>,
    timer: slint::Timer,
}

impl Controller {
    pub(super) fn allow_dragging(&self) {
        let mut token = slint::DataTransfer::default();
        // Not something that other apps could take, so the drag stays in the window.
        token.set_user_data(Rc::new(()));
        self.with_app(|app| app.set_drag_token(token));
    }

    /// The track in row `from` goes in front of the row `gap`, with the others that are selected if it is
    /// one of them.
    pub(super) fn move_track(&self, list: TrackList, track: i64, from: usize, gap: usize) {
        let rows = self.rows_to_move(list, track, from);
        let moves = moves(&rows, gap);
        if moves.is_empty() {
            return;
        }
        match list {
            TrackList::Queue => {
                // They are the user's own choice now, and Autoplay doesn't take them out again.
                rows.iter().for_each(|(_, track)| self.autoplay.borrow_mut().adopt(*track));
                self.player.move_upcoming(moves);
            }
            TrackList::Page => self.move_in_playlist(moves),
            // These have no order of their own.
            TrackList::Expanded => {}
        }
    }

    /// For the demo: the seventh row on its way to the second.
    pub fn show_dragging(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let position = |y| LogicalPosition::new(500.0, y);
        let button = PointerEventButton::Left;
        ui.window().dispatch_event(WindowEvent::PointerPressed { position: position(460.0), button });
        for y in [440.0, 300.0, 155.0] {
            ui.window().dispatch_event(WindowEvent::PointerMoved { position: position(y) });
        }
    }

    fn move_in_playlist(&self, moves: Vec<Move>) {
        let Some(playlist) = self.open_playlist_id() else { return };
        let list = self.browser.shown();
        let sources: BTreeSet<_> = moves.iter().filter_map(|&step| list.move_track(step)).collect();
        self.query(
            move |library| library.db().move_in_playlist(playlist, &moves),
            move |c, moved| {
                if moved {
                    // Its artwork is made of the first covers.
                    c.refresh_playlists();
                    c.moves.sources.borrow_mut().extend(sources);
                    c.moves.timer.start(slint::TimerMode::SingleShot, QUIET, || post(Self::sync_moves));
                }
                // Shows how it really is, if that is different.
                c.refresh_open_playlist();
            },
        );
    }

    fn sync_moves(self: &Rc<Self>) {
        for source in self.moves.sources.take() {
            self.sync_playlists(source, true);
        }
    }
}
