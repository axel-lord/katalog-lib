//! [Sender] impl

#[cfg(feature = "serde")]
use ::serde::Serialize;

#[cfg(feature = "serde")]
use crate::error::SerializeMessageError;

use crate::{Message, channel::OutgoingSender, util::KeySizeError};

/// Error which may occurr when sending byte messages.
#[derive(Debug, ::thiserror::Error)]
pub enum SendError<'a, T: ?Sized> {
    /// Key was too large.
    #[error(transparent)]
    KeySize(#[from] KeySizeError),
    /// No receiver was available.
    #[error("no receiver available for message")]
    Disconnected(Message<'a, T>),
}

#[cfg(feature = "serde")]
/// Error which may occurr when sending serialized messages.
#[derive(Debug, ::thiserror::Error)]
pub enum SendSerializedError<'a, T: ?Sized> {
    /// Key was too large.
    #[error(transparent)]
    KeySize(#[from] KeySizeError),
    /// Message could not be serialized.
    #[error("could not serialize message\n{0}")]
    Serialize(#[from] ::rmp_serde::encode::Error),
    /// No receiver was available.
    #[error("no receiver available for message")]
    Disconnected(Message<'a, T>),
}

#[cfg(feature = "serde")]
impl<'a, T: ?Sized> From<SerializeMessageError> for SendSerializedError<'a, T> {
    fn from(value: SerializeMessageError) -> Self {
        match value {
            SerializeMessageError::KeySize(err) => SendSerializedError::KeySize(err),
            SerializeMessageError::Serialize(err) => SendSerializedError::Serialize(err),
        }
    }
}

/// Sender used to send messages on a channel.
#[derive(Debug, Clone)]
pub struct Sender {
    /// Inner sender.
    tx: OutgoingSender,
}

impl Sender {
    /// Create a new sender.
    pub(crate) const fn new(tx: OutgoingSender) -> Self {
        Self { tx }
    }

    /// Send a byte message through the ipc channel.
    ///
    /// # Errors
    /// If the message is malformed, or the channel has been closed.
    pub fn send<'a>(&self, message: Message<'a, [u8]>) -> Result<(), SendError<'a, [u8]>> {
        self.tx
            .send(message.concat()?)
            .map_err(move |_| SendError::Disconnected(message))
    }

    #[cfg(feature = "serde")]
    /// Send a serialized message through the ipc channel.
    ///
    /// # Errors
    /// If the message is malformed, or the channel has been closed.
    pub fn send_serialized<'a, T>(
        &self,
        message: Message<'a, T>,
    ) -> Result<(), SendSerializedError<'a, T>>
    where
        T: Serialize,
    {
        self.tx
            .send(message.serialized()?)
            .map_err(|_| SendSerializedError::Disconnected(message))
    }
}
