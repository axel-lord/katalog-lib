//!  [Message] implementation.

use ::bytes::Bytes;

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
        T: ::serde::Serialize,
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
