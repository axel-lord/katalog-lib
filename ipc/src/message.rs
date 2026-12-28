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
#[derive(Debug)]
pub struct Message<'a, T: ?Sized> {
    /// Key of message.
    pub key: &'a [u8],
    /// Body of message.
    pub body: &'a T,
}

impl<'a, T: ?Sized> Message<'a, T> {
    #[cfg(all(feature = "serde", feature = "label"))]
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

    #[cfg(all(feature = "serde", feature = "label"))]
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

    #[cfg(feature = "serde")]
    /// Get a full message by serializing the body.
    pub(crate) fn serialized(self) -> Result<Bytes, SerializeMessageError>
    where
        T: Serialize,
    {
        use ::bytes::BufMut;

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
