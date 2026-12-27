//! [Sender] impl

use ::bytes::{BufMut, Bytes};
use ::katalog_lib_label::Label;
use ::serde::Serialize;

use crate::{
    channel::OutgoingSender,
    util::{self, KeySizeError},
};

/// A [Message] could not be serialized.
#[derive(Debug, ::thiserror::Error)]
pub enum SerializeMessageError {
    /// Key was too large.
    #[error(transparent)]
    KeySize(#[from] KeySizeError),
    /// Message could not be serialized.
    #[error("could not serialize message\n{0}")]
    Serialize(#[from] ::rmp_serde::encode::Error),
}

/// A key-body message pair.
#[derive(Debug)]
pub struct Message<'a, T: ?Sized> {
    /// Key of message.
    pub key: &'a [u8],
    /// Body of message.
    pub body: &'a T,
}

impl<'a, T: ?Sized> Message<'a, T> {
    /// Create a message according to a label type, with
    /// the label as key.
    pub const fn with_label<L>(body: &'a T) -> Self
    where
        L: Label<&'a [u8], Target = T>,
    {
        Self {
            key: L::LABEL,
            body,
        }
    }

    /// Create a message according to a label type, with
    /// the label as key.
    ///
    /// Unlike [with_label][Message::with_label] this function accepts
    /// [str] labels.
    pub const fn with_str_label<L>(body: &'a T) -> Self
    where
        L: Label<&'a str, Target = T>,
    {
        Self {
            key: L::LABEL.as_bytes(),
            body,
        }
    }

    /// Get a full message by serializing the body.
    pub(crate) fn serialized(self) -> Result<Bytes, SerializeMessageError>
    where
        T: Serialize,
    {
        let Message { key, body } = self;
        let msg = util::message_with_key(key)?.writer();
        let mut ser = ::rmp_serde::Serializer::new(msg);
        body.serialize(&mut ser)?;
        let msg = ser.into_inner().into_inner();

        Ok(msg.into())
    }

    /// Get a full message by combining the message and key.
    pub(crate) fn concat(self) -> Result<Bytes, KeySizeError>
    where
        T: AsRef<[u8]>,
    {
        let Message { key, body } = self;
        let mut msg = util::message_with_key(key)?;
        msg.extend_from_slice(body.as_ref());

        Ok(msg.into())
    }
}

impl<T: ?Sized> Copy for Message<'_, T> {}
impl<T: ?Sized> Clone for Message<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}

/// Error which may occurr when sending messages.
#[derive(Debug, ::thiserror::Error)]
pub enum SendError<'a, T: ?Sized> {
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

impl<'a, T: ?Sized> From<SerializeMessageError> for SendError<'a, T> {
    fn from(value: SerializeMessageError) -> Self {
        match value {
            SerializeMessageError::KeySize(err) => SendError::KeySize(err),
            SerializeMessageError::Serialize(err) => SendError::Serialize(err),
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

    /// Send a serialized message through the ipc channel.
    ///
    /// # Errors
    /// If the message is malformed, or the channel has been closed.
    pub fn send_serialized<'a, T>(&self, message: Message<'a, T>) -> Result<(), SendError<'a, T>>
    where
        T: Serialize,
    {
        self.tx
            .send(message.serialized()?)
            .map_err(|_| SendError::Disconnected(message))
    }
}
