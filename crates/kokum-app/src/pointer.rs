//! Follows the pointer while the window is resized below it. If the mouse stays still, the system
//! doesn't tell its new position in the window, and Slint would send the next click to the old one.

use std::cell::Cell;
use std::rc::Rc;

use slint::platform::{PointerEventButton, WindowEvent};
use slint::winit_030::winit::event::{ElementState, MouseButton, WindowEvent as Event};
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{PhysicalSize, Window};

#[derive(Default)]
pub struct Pointer {
    /// In physical pixels.
    position: Cell<Option<(f64, f64)>>,
    /// The window's width when the resize began, until its result is known.
    before: Cell<Option<u32>>,
    /// The position was worked out here, so Slint doesn't know it.
    ours: Cell<bool>,
}

impl Pointer {
    pub fn follow(window: &Window) -> Rc<Self> {
        let pointer = Rc::new(Self::default());
        let this = pointer.clone();
        window.on_winit_window_event(move |window, event| this.event(window, event));
        pointer
    }

    /// The window is about to change its size, with its top right corner in place.
    pub fn resizing(&self, window: &Window) {
        self.before.set(Some(window.size().width));
    }

    /// The window has its new size: updates what is below the pointer.
    pub fn resized(&self, window: &Window) {
        self.before.set(None);
        if self.ours.get()
            && let Some(position) = self.logical(window)
        {
            window.dispatch_event(WindowEvent::PointerMoved { position });
        }
    }

    fn event(&self, window: &Window, event: &Event) -> EventResult {
        match event {
            Event::CursorMoved { position, .. } => {
                self.position.set(Some((position.x, position.y)));
                self.ours.set(false);
            }
            Event::CursorLeft { .. } => {
                self.position.set(None);
                self.ours.set(false);
            }
            Event::Resized(size) => self.shift(PhysicalSize::new(size.width, size.height)),
            Event::MouseInput { state, button, .. } if self.ours.get() => {
                let Some(position) = self.logical(window) else { return EventResult::Propagate };
                let button = match button {
                    MouseButton::Left => PointerEventButton::Left,
                    MouseButton::Right => PointerEventButton::Right,
                    MouseButton::Middle => PointerEventButton::Middle,
                    _ => return EventResult::Propagate,
                };
                window.dispatch_event(match state {
                    ElementState::Pressed => WindowEvent::PointerPressed { position, button },
                    ElementState::Released => WindowEvent::PointerReleased { position, button },
                });
                return EventResult::PreventDefault;
            }
            _ => {}
        }
        EventResult::Propagate
    }

    fn shift(&self, size: PhysicalSize) {
        let (Some(before), Some((x, y))) = (self.before.get(), self.position.get()) else { return };
        let x = x + f64::from(size.width) - f64::from(before);
        // Outside, the system has already told the new position.
        if size.width != before && x >= 0.0 && x < size.width.into() && y < size.height.into() {
            self.position.set(Some((x, y)));
            self.ours.set(true);
            self.before.set(Some(size.width));
        }
    }

    fn logical(&self, window: &Window) -> Option<slint::LogicalPosition> {
        let scale = window.scale_factor();
        self.position.get().map(|(x, y)| slint::LogicalPosition::new(x as f32 / scale, y as f32 / scale))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(start: (f64, f64), before: u32, sizes: &[(u32, u32)]) -> (Option<(f64, f64)>, bool) {
        let pointer = Pointer::default();
        pointer.position.set(Some(start));
        pointer.before.set(Some(before));
        sizes.iter().for_each(|(w, h)| pointer.shift(PhysicalSize::new(*w, *h)));
        (pointer.position.get(), pointer.ours.get())
    }

    #[test]
    fn the_pointer_keeps_its_distance_from_the_right_edge() {
        assert_eq!(after((1408.0, 72.0), 1440, &[(359, 513)]), (Some((327.0, 72.0)), true));
        assert_eq!(after((327.0, 72.0), 359, &[(1440, 900)]), (Some((1408.0, 72.0)), true));
        // The same size twice, or an intermediate one.
        assert_eq!(after((1408.0, 72.0), 1440, &[(359, 513), (359, 513)]).0, Some((327.0, 72.0)));
        assert_eq!(after((327.0, 72.0), 359, &[(1080, 640), (1440, 900)]).0, Some((1408.0, 72.0)));
    }

    #[test]
    fn a_position_that_is_already_new_is_kept() {
        assert_eq!(after((327.0, 72.0), 1440, &[(359, 513)]), (Some((327.0, 72.0)), false));
        assert_eq!(after((1408.0, 72.0), 359, &[(1440, 900)]), (Some((1408.0, 72.0)), false));
    }
}
