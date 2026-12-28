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
        sender::SendError,
        util::{KeyExtractionError, KeySizeError},
    };

    #[cfg(feature = "serde")]
    pub use crate::sender::{SendSerializedError, SerializeMessageError};
}

pub use crate::{
    config::Config,
    dispatcher::{Dispatcher, DispatcherBuilder, register::Register},
    sender::{Message, Sender},
    util::{KeySize, MessageSize},
};
