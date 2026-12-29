//! Ipc library.

mod channel;
mod config;
mod dispatcher;
mod exchange;
mod message;
mod oneshot;
mod sender;
mod util;

pub mod error {
    //! Error types returned by functions in crate.

    pub use crate::{
        dispatcher::{ConnectError, DispatchError, ListenError, MissingHandlerError},
        exchange::ExchangeError,
        oneshot::OneshotError,
        sender::SendError,
        util::{KeyExtractionError, KeySizeError},
    };

    #[cfg(feature = "serde")]
    pub use crate::message::SerializeMessageError;
}

pub use crate::{
    config::Config,
    dispatcher::{Dispatcher, DispatcherBuilder, register::Register},
    exchange::exchange,
    message::Message,
    oneshot::oneshot,
    sender::Sender,
};
