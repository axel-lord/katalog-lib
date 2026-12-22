//! Ipc library.

pub mod channel;
pub mod dispatcher;
pub mod util;

mod connection;
mod listener;

#[doc(inline)]
pub use util::{KeySize, MessageSize};
