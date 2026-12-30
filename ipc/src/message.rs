//!  [Message] implementation.

use ::core::fmt::{self, Debug};

use ::bytes::{Bytes, BytesMut};

use crate::util::{self, KeySize, KeySizeError};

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

/// A message that has been sealed and is ready to be sent.
///
/// Cloning a sealed message is cheap.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SealedMessage {
    /// Content of message.
    pub(crate) content: Bytes,
}

impl SealedMessage {
    /// Get key-body pair of sealed message.
    fn key_body(&self) -> (&[u8], &[u8]) {
        let (key_size, r) = self
            .content
            .split_first_chunk()
            .expect("message should contain a key size");
        let key_size = KeySize::from_le_bytes(*key_size);
        r.split_at(key_size.into())
    }

    /// Get an [unsealed][Message] messag from this sealed message.
    pub fn unsealed(&self) -> Message<Bytes, Bytes> {
        let (key, body) = self.key_body();
        let (key, body) = (self.content.slice_ref(key), self.content.slice_ref(body));
        Message { key, body }
    }
}

impl Debug for SealedMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fn fmt_bytes(bytes: &[u8]) -> impl fmt::Debug {
            fmt::from_fn(|f| {
                for chunk in bytes.utf8_chunks() {
                    f.write_str(chunk.valid())?;

                    if !chunk.invalid().is_empty() {
                        f.write_str("\u{FFFD}")?;
                    }
                }
                Ok(())
            })
        }
        let (key, body) = self.key_body();
        f.debug_struct("SealedMessage")
            .field("key", &fmt_bytes(key))
            .field("body", &fmt_bytes(body))
            .finish()
    }
}

/// A key-body message pair.
#[derive(Debug, Clone, Copy)]
pub struct Message<K, T> {
    /// Key of message.
    pub key: K,
    /// Body of message.
    pub body: T,
}

impl<K, T> Message<K, T> {
    /// Get a `Message<Bytes, Bytes>` with the same content as the current message.
    pub fn to_bytes_message(&self) -> Message<Bytes, Bytes>
    where
        K: AsRef<[u8]>,
        T: AsRef<[u8]>,
    {
        let mut key = BytesMut::new();
        key.extend_from_slice(self.key.as_ref());

        let mut body = BytesMut::new();
        body.extend_from_slice(self.body.as_ref());

        let key = Bytes::from(key);
        let body = Bytes::from(body);

        Message { key, body }
    }

    /// Maps `Message<K, T> to `Message<V, T>` using the provided function.
    pub fn map_key<V, F>(self, f: F) -> Message<V, T>
    where
        F: FnOnce(K) -> V,
    {
        let Self { key, body } = self;
        Message { key: f(key), body }
    }

    /// Maps `Message<K, T> to `Message<K, V>` using the provided function.
    pub fn map_body<V, F>(self, f: F) -> Message<K, V>
    where
        F: FnOnce(T) -> V,
    {
        let Self { key, body } = self;
        Message { key, body: f(body) }
    }

    /// Get a message referencing the key and body of this message.
    pub const fn by_ref(&self) -> Message<&K, &T> {
        let Self { key, body } = self;
        Message { key, body }
    }

    /// Get a message referencing the body and copying the key.
    pub const fn body_by_ref(&self) -> Message<K, &T>
    where
        K: Copy,
    {
        let Self { key, body } = self;
        Message { key: *key, body }
    }

    /// Get a `by_ref` message where the body is a string reference, if it is valid utf-8.
    pub fn by_ref_utf8(&self) -> Option<Message<&K, &str>>
    where
        T: AsRef<[u8]>,
    {
        let Self { key, body } = self;
        let body = str::from_utf8(body.as_ref()).ok()?;
        Some(Message { key, body })
    }

    /// Get a message with a key and boyf of the `&[u8]` type.
    pub fn as_slices(&self) -> Message<&[u8], &[u8]>
    where
        K: AsRef<[u8]>,
        T: AsRef<[u8]>,
    {
        let Self { key, body } = self;
        Message {
            key: key.as_ref(),
            body: body.as_ref(),
        }
    }

    /// Get a [sealed][SealedMessage] message from this message.
    ///
    /// # Errors
    /// If the key is too long a [KeySizeError] is returned.
    pub fn sealed(&self) -> Result<SealedMessage, KeySizeError>
    where
        K: AsRef<[u8]>,
        T: AsRef<[u8]>,
    {
        let Message { key, body } = self;
        let mut msg = util::message_with_key(key.as_ref())?;
        msg.extend_from_slice(body.as_ref());
        Ok(SealedMessage {
            content: msg.into(),
        })
    }

    #[cfg(feature = "serde")]
    /// Get a [sealed][SealedMessage] by serializing the body of this message.
    ///
    /// # Errors
    /// If the key is too long the [KeySize][SerializeMessageError::KeySize] variant
    /// is returned.
    ///
    /// If the message can't be serialized the [Serialize][SerializeMessageError::Serialize]
    /// variant is returned.
    pub fn serialized(&self) -> Result<SealedMessage, SerializeMessageError>
    where
        K: AsRef<[u8]>,
        T: ::serde::Serialize,
    {
        use ::bytes::BufMut;

        let Message { key, body } = self;
        let msg = util::message_with_key(key.as_ref())?.writer();
        let mut ser = ::rmp_serde::Serializer::new(msg);
        body.serialize(&mut ser)?;

        Ok(SealedMessage {
            content: ser.into_inner().into_inner().into(),
        })
    }

    #[cfg(feature = "serde")]
    /// Get a deserialized message by deserializing the body of this message.
    ///
    /// The key of the message will be a reference to the key of this message.
    ///
    /// # Errors
    /// If the deserialization fails the error is forwarded.
    pub fn deserialized<'t, V>(&'t self) -> Result<Message<&'t K, V>, ::rmp_serde::decode::Error>
    where
        T: AsRef<[u8]>,
        V: ::serde::Deserialize<'t>,
    {
        let body = ::rmp_serde::from_slice(self.body.as_ref())?;
        Ok(Message {
            key: &self.key,
            body,
        })
    }

    #[cfg(feature = "serde")]
    /// Deserialize the body of this message.
    ///
    /// # Errors
    /// If the deserialization fails the error is forwarded.
    pub fn deserialized_body<'t, V>(&'t self) -> Result<V, ::rmp_serde::decode::Error>
    where
        T: AsRef<[u8]>,
        V: ::serde::Deserialize<'t>,
    {
        ::rmp_serde::from_slice(self.body.as_ref())
    }
}

impl<'a, T> Message<&'a [u8], T> {
    #[cfg(all(feature = "serde", feature = "label"))]
    /// Create a message according to a label type, with
    /// the label as key.
    pub const fn with_label<L>(body: T) -> Self
    where
        L: ::katalog_lib_label::Label<&'a [u8], Target = T>,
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
        L: ::katalog_lib_label::Label<&'a str, Target = T>,
    {
        Self {
            key: L::LABEL.as_bytes(),
            body,
        }
    }
}

#[cfg(feature = "serde")]
impl<K, T> ::serde::Serialize for Message<K, T>
where
    K: ::serde::Serialize,
    T: ::serde::Serialize,
{
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: ::serde::Serializer,
    {
        use ::serde::ser::SerializeStruct;

        let mut state = serializer.serialize_struct("Message", 2)?;
        state.serialize_field("key", &self.key)?;
        state.serialize_field("body", &self.body)?;
        state.end()
    }
}
#[cfg(feature = "serde")]
impl<'de, K, T> ::serde::Deserialize<'de> for Message<K, T>
where
    K: ::serde::Deserialize<'de>,
    T: ::serde::Deserialize<'de>,
{
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: ::serde::Deserializer<'de>,
    {
        use ::core::{fmt, marker::PhantomData};

        use ::serde::{Deserialize, Deserializer, de};

        const FIELDS: &[&str] = &["key", "body"];

        enum Field {
            Key,
            Body,
            Other,
        }
        impl<'de> Deserialize<'de> for Field {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: Deserializer<'de>,
            {
                struct Visitor;
                impl<'de> de::Visitor<'de> for Visitor {
                    type Value = Field;

                    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                        formatter.write_str("`key` or `body`")
                    }

                    fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E>
                    where
                        E: de::Error,
                    {
                        match v {
                            0 => Ok(Field::Key),
                            1 => Ok(Field::Body),
                            _ => Ok(Field::Other),
                        }
                    }

                    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E>
                    where
                        E: de::Error,
                    {
                        match v {
                            "key" => Ok(Field::Key),
                            "body" => Ok(Field::Body),
                            _ => Ok(Field::Other),
                        }
                    }

                    fn visit_bytes<E>(self, v: &[u8]) -> Result<Self::Value, E>
                    where
                        E: de::Error,
                    {
                        match v {
                            b"key" => Ok(Field::Key),
                            b"body" => Ok(Field::Body),
                            _ => Ok(Field::Other),
                        }
                    }
                }

                deserializer.deserialize_identifier(Visitor)
            }
        }

        struct Visitor<'de, K, T>(PhantomData<(&'de (), Message<K, T>)>);
        impl<'de, K, T> de::Visitor<'de> for Visitor<'de, K, T>
        where
            K: Deserialize<'de>,
            T: Deserialize<'de>,
        {
            type Value = Message<K, T>;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("struct Message")
            }

            fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
            where
                A: de::SeqAccess<'de>,
            {
                let Some(key) = seq.next_element::<K>()? else {
                    return Err(de::Error::invalid_length(
                        0,
                        &"struct Message with 2 elements",
                    ));
                };
                let Some(body) = seq.next_element::<T>()? else {
                    return Err(de::Error::invalid_length(
                        1,
                        &"struct Message with 2 elements",
                    ));
                };

                Ok(Message { key, body })
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: de::MapAccess<'de>,
            {
                let mut key = None;
                let mut body = None;

                while let Some(k) = map.next_key()? {
                    match k {
                        Field::Key => {
                            if key.is_some() {
                                return Err(de::Error::duplicate_field("key"));
                            }
                            key = Some(map.next_value::<K>()?);
                        }
                        Field::Body => {
                            if body.is_some() {
                                return Err(de::Error::duplicate_field("body"));
                            }
                            body = Some(map.next_value::<T>()?);
                        }
                        Field::Other => {
                            _ = map.next_value::<de::IgnoredAny>()?;
                        }
                    }
                }

                let Some(key) = key else {
                    return Err(de::Error::missing_field("key"));
                };
                let Some(body) = body else {
                    return Err(de::Error::missing_field("body"));
                };
                Ok(Message { key, body })
            }
        }

        deserializer.deserialize_struct("Message", FIELDS, Visitor(PhantomData))
    }
}
