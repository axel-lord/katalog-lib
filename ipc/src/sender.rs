//! [Sender] impl

#[cfg(feature = "serde")]
use ::serde::Serialize;

#[cfg(feature = "serde")]
use crate::error::SerializeMessageError;

use crate::{Message, channel::OutgoingSender, util::KeySizeError};

/// Error which may occurr when sending byte messages.
#[derive(Debug, ::thiserror::Error)]
pub enum SendError<K, T> {
    /// Key was too large.
    #[error(transparent)]
    KeySize(#[from] KeySizeError),
    /// No receiver was available.
    #[error("no receiver available for message")]
    Disconnected(Message<K, T>),
}

#[cfg(feature = "serde")]
/// Error which may occurr when sending serialized messages.
#[derive(Debug, ::thiserror::Error)]
pub enum SendSerializedError<K, T> {
    /// Key was too large.
    #[error(transparent)]
    KeySize(#[from] KeySizeError),
    /// Message could not be serialized.
    #[error("could not serialize message\n{0}")]
    Serialize(#[from] ::rmp_serde::encode::Error),
    /// No receiver was available.
    #[error("no receiver available for message")]
    Disconnected(Message<K, T>),
}

#[cfg(feature = "serde")]
impl<K, T> From<SerializeMessageError> for SendSerializedError<K, T> {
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
    pub fn send<K, T>(&self, message: Message<K, T>) -> Result<(), SendError<K, T>>
    where
        K: AsRef<[u8]>,
        T: AsRef<[u8]>,
    {
        self.tx
            .send(message.concat()?)
            .map_err(|_| SendError::Disconnected(message))
    }

    #[cfg(feature = "serde")]
    /// Send a serialized message through the ipc channel.
    ///
    /// # Errors
    /// If the message is malformed, or the channel has been closed.
    pub fn send_serialized<K, T>(
        &self,
        message: Message<K, T>,
    ) -> Result<(), SendSerializedError<K, T>>
    where
        K: AsRef<[u8]>,
        T: Serialize,
    {
        self.tx
            .send(message.serialized()?)
            .map_err(|_| SendSerializedError::Disconnected(message))
    }
}
