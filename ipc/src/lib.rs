//! Ipc library.

mod channel;
mod config;
mod dispatcher;
mod message;
mod oneshot;
mod sender;
mod util;

pub mod error {
    //! Error types returned by functions in crate.

    pub use crate::{
        dispatcher::{ConnectError, DispatchError, ListenError, MissingHandlerError},
        oneshot::OneshotError,
        sender::SendError,
        util::{KeyExtractionError, KeySizeError},
    };

    #[cfg(feature = "serde")]
    pub use crate::{
        message::SerializeMessageError, oneshot::OneshotSerializedError,
        sender::SendSerializedError,
    };
}

pub use crate::{
    config::Config,
    dispatcher::{Dispatcher, DispatcherBuilder, register::Register},
    message::Message,
    oneshot::oneshot,
    sender::Sender,
    util::{KeySize, MessageSize},
};

#[cfg(feature = "serde")]
pub use crate::oneshot::oneshot_serialized;
