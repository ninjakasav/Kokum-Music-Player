//! A named event of Windows. It is there as long as the Kokum that made it, however that one ends.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
use windows::core::{HSTRING, Result};

pub(super) struct Event(OwnedHandle);

impl Event {
    /// The event, or `None` if another program has it; that one is told.
    pub(super) fn first(name: &str) -> Result<Option<Self>> {
        // Every user who is signed in has their own.
        let name = HSTRING::from(format!("Local\\{name}-started-again"));
        // SAFETY: the name outlives the call. The last error is from it, as nothing comes between them.
        let (handle, exists) = unsafe {
            let handle = CreateEventW(None, false, false, &name)?;
            (handle, GetLastError() == ERROR_ALREADY_EXISTS)
        };
        // SAFETY: the handle is new, and nobody else closes it.
        let event = Self(unsafe { OwnedHandle::from_raw_handle(handle.0) });
        if !exists {
            return Ok(Some(event));
        }
        // SAFETY: neither needs more than a valid handle. Only the program that the user has just started
        // may let another one come to the front; without that, its button in the taskbar blinks.
        unsafe {
            if let Err(e) = AllowSetForegroundWindow(ASFW_ANY) {
                log::info!("the window may stay behind others: {e}");
            }
            SetEvent(event.handle())?;
        }
        Ok(None)
    }

    /// Until it is told. Returns whether to wait again.
    pub(super) fn wait(&self) -> bool {
        // SAFETY: the handle is open as long as `self`.
        unsafe { WaitForSingleObject(self.handle(), INFINITE) == WAIT_OBJECT_0 }
    }

    fn handle(&self) -> HANDLE {
        HANDLE(self.0.as_raw_handle())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_start_tells_the_first() {
        let name = format!("kokum-test-{}", std::process::id());
        let first = Event::first(&name).unwrap().unwrap();
        // Before the first one listens, which isn't too early.
        assert!(Event::first(&name).unwrap().is_none());
        assert!(first.wait());
        drop(first);
        assert!(Event::first(&name).unwrap().is_some());
    }
}
