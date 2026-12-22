//! Ipc library.

pub mod channel;
pub mod dispatcher;
pub mod util;

mod listener;

#[doc(inline)]
pub use util::{KeySize, MessageSize};
