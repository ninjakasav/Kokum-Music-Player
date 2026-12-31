//! What the system has to offer. Everything else in Kokum is the same everywhere, and finds in here what
//! it needs under the same names. The window itself is in `controller/window.rs`.

#[cfg(not(phone))]
mod desktop;
#[cfg(phone)]
mod phone;

#[cfg(not(phone))]
pub use desktop::*;
#[cfg(phone)]
pub use phone::*;
