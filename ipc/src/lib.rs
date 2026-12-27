//! Ipc library.

mod channel;
mod config;
mod dispatcher;
mod sender;
mod util;

pub mod error {
    //! Error types returned by functions in crate.

    pub use crate::{
        dispatcher::{ConnectError, DispatchError, ListenError, MissingHandlerError},
        sender::{SendError, SerializeMessageError},
        util::{KeyExtractionError, KeySizeError},
    };
}

pub use crate::{
    config::Config,
    dispatcher::{Dispatcher, DispatcherBuilder, register::Register},
    sender::{Message, Sender},
    util::{KeySize, MessageSize},
};
