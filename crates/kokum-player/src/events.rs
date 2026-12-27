//! mpv's events with their playlist entry ids, which the `libmpv2` crate leaves out. Without them
//! an event can't be matched to a track when files end faster than their events are read.

use std::ffi::CStr;

use libmpv2::Mpv;
use libmpv2_sys as sys;

pub enum MpvEvent {
    Started {
        entry: i64,
    },
    Loaded,
    Failed {
        entry: i64,
        reason: String,
    },
    /// An observed property changed.
    Property,
    /// An output came or went.
    Devices,
    /// A file is open, and waits for [`go_on`] before it plays.
    Opened {
        hook: u64,
    },
}

/// The `id` under which to observe the list of outputs; any other is a [`MpvEvent::Property`].
pub const DEVICES: u64 = 1;

/// Makes mpv wait whenever it has opened a file.
pub fn stop_when_opened(mpv: &Mpv) {
    // SAFETY: the handle is valid for as long as `mpv`, and mpv copies the name.
    let result = unsafe { sys::mpv_hook_add(mpv.ctx.as_ptr(), 0, c"on_preloaded".as_ptr(), 0) };
    if result < 0 {
        log::warn!("mpv has no hooks: {result}");
    }
}

pub fn go_on(mpv: &Mpv, hook: u64) {
    // SAFETY: the handle is valid for as long as `mpv`. The number comes from mpv.
    unsafe { sys::mpv_hook_continue(mpv.ctx.as_ptr(), hook) };
}

/// The next waiting event, without blocking.
pub fn poll(mpv: &Mpv) -> Option<MpvEvent> {
    loop {
        // SAFETY: the handle is valid for as long as `mpv`, and only the player's thread waits on
        // it, so the event stays valid until the next call. `data` has the type the id implies.
        unsafe {
            let event = &*sys::mpv_wait_event(mpv.ctx.as_ptr(), 0.0);
            match event.event_id {
                sys::mpv_event_id_MPV_EVENT_NONE => return None,
                sys::mpv_event_id_MPV_EVENT_START_FILE => {
                    let start = &*event.data.cast::<sys::mpv_event_start_file>();
                    return Some(MpvEvent::Started { entry: start.playlist_entry_id });
                }
                sys::mpv_event_id_MPV_EVENT_FILE_LOADED => return Some(MpvEvent::Loaded),
                sys::mpv_event_id_MPV_EVENT_PROPERTY_CHANGE if event.reply_userdata == DEVICES => {
                    return Some(MpvEvent::Devices);
                }
                sys::mpv_event_id_MPV_EVENT_PROPERTY_CHANGE => return Some(MpvEvent::Property),
                sys::mpv_event_id_MPV_EVENT_HOOK => {
                    let hook = &*event.data.cast::<sys::mpv_event_hook>();
                    return Some(MpvEvent::Opened { hook: hook.id });
                }
                sys::mpv_event_id_MPV_EVENT_END_FILE => {
                    let end = &*event.data.cast::<sys::mpv_event_end_file>();
                    if end.reason == sys::mpv_end_file_reason_MPV_END_FILE_REASON_ERROR {
                        let reason = CStr::from_ptr(sys::mpv_error_string(end.error));
                        return Some(MpvEvent::Failed {
                            entry: end.playlist_entry_id,
                            reason: reason.to_string_lossy().into_owned(),
                        });
                    }
                }
                _ => {}
            }
        }
    }
}
