//!  [Message] implementation.

use ::bytes::Bytes;

#[cfg(all(feature = "serde", feature = "label"))]
use ::katalog_lib_label::Label;

#[cfg(feature = "serde")]
use ::serde::Serialize;

use crate::util::{self, KeySizeError};

#[cfg(feature = "serde")]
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
#[derive(Debug, Clone, Copy)]
pub struct Message<K, T> {
    /// Key of message.
    pub key: K,
    /// Body of message.
    pub body: T,
}

impl<'a, T> Message<&'a [u8], T> {
    #[cfg(all(feature = "serde", feature = "label"))]
    /// Create a message according to a label type, with
    /// the label as key.
    pub const fn with_label<L>(body: T) -> Self
    where
        L: Label<&'a [u8], Target = T>,
    {
        Self {
            key: L::LABEL,
            body,
        }
    }

    #[cfg(all(feature = "serde", feature = "label"))]
    /// Create a message according to a label type, with
    /// the label as key.
    ///
    /// Unlike [with_label][Message::with_label] this function accepts
    /// [str] labels.
    pub const fn with_str_label<L>(body: T) -> Self
    where
        L: Label<&'a str, Target = T>,
    {
        Self {
            key: L::LABEL.as_bytes(),
            body,
        }
    }
}

impl<K, T> Message<K, T> {
    /// Get a full message by combining the message and key.
    pub(crate) fn concat(&self) -> Result<Bytes, KeySizeError>
    where
        K: AsRef<[u8]>,
        T: AsRef<[u8]>,
    {
        let Message { key, body } = self;
        let mut msg = util::message_with_key(key.as_ref())?;
        msg.extend_from_slice(body.as_ref());

        Ok(msg.into())
    }

    #[cfg(feature = "serde")]
    /// Get a full message by serializing the body.
    pub(crate) fn serialized(&self) -> Result<Bytes, SerializeMessageError>
    where
        K: AsRef<[u8]>,
        T: Serialize,
    {
        use ::bytes::BufMut;

        let Message { key, body } = self;
        let msg = util::message_with_key(key.as_ref())?.writer();
        let mut ser = ::rmp_serde::Serializer::new(msg);
        body.serialize(&mut ser)?;
        let msg = ser.into_inner().into_inner();

        Ok(msg.into())
    }
}
