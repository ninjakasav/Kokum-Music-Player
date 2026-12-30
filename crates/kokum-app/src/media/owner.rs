//! Windows gives media controls only to a window. Kokum's own comes and goes with the tray, so they get one
//! that is never shown.

use std::ffi::c_void;

use windows::Media::SystemMediaTransportControls;
use windows::Storage::Streams::RandomAccessStreamReference;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WINDOW_STYLE,
};
use windows::core::{Result, factory, w};

/// Belongs to the thread that made it, which has to handle its messages.
pub(super) struct Owner(HWND);

impl Owner {
    pub(super) fn new() -> Result<Self> {
        // SAFETY: the names are constants that end with a zero, and the class is one of the system's.
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!("Kokum"),
                WINDOW_STYLE::default(),
                0,
                0,
                0,
                0,
                None,
                None,
                None,
                None,
            )
        };
        window.map(Self)
    }

    pub(super) fn handle(&self) -> *mut c_void {
        self.0.0
    }

    /// Takes the cover away with the next change of the track; souvlaki can only replace it.
    pub(super) fn clear_cover(&self) -> Result<()> {
        let controls = factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()?;
        // SAFETY: the window exists as long as `self`.
        let controls: SystemMediaTransportControls = unsafe { controls.GetForWindow(self.0) }?;
        controls.DisplayUpdater()?.SetThumbnail(None::<&RandomAccessStreamReference>)
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        // SAFETY: the window was made by this thread, as `HWND` can't be sent to another.
        if let Err(e) = unsafe { DestroyWindow(self.0) } {
            log::warn!("the media controls' window: {e}");
        }
    }
}
