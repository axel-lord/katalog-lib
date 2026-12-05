//! Ipc library.

pub mod channel;
pub mod dispatcher;
pub mod util;

#[doc(inline)]
pub use util::{KeySize, MessageSize};
