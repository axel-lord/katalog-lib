//!  [Message] implementation.

use ::core::{
    fmt::{self, Debug},
    hash::Hash,
};

use ::bytes::{Buf, BufMut, Bytes, BytesMut};

#[cfg(feature = "serde")]
/// A [Message] could not be serialized.
#[derive(Debug, ::thiserror::Error)]
pub enum SerializeMessageError {
    /// Message could not be serialized.
    #[error("could not serialize message\n{0}")]
    Serialize(#[from] ::rmp_serde::encode::Error),
}

#[cfg(feature = "serde")]
/// A [Message] could not be deserialized.
#[derive(Debug, ::thiserror::Error)]
pub enum DeserializeMessageError {
    /// Message could not be serialized.
    #[error("could not deserialize message\n{0}")]
    Deserialize(#[from] ::rmp_serde::decode::Error),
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
    /// Create a new sealed message.
    pub(crate) fn new(content: Bytes) -> Result<Self, Bytes> {
        let mut v = content.clone();
        let Ok(key_size) = v.try_get_u64_le() else {
            return Err(content);
        };
        if (v.len() as u64) < key_size {
            return Err(content);
        }
        Ok(Self { content })
    }

    /// Get key-body pair of sealed message.
    fn key_body(&self) -> (Bytes, Bytes) {
        let mut content = self.content.clone();
        let key_size = content.get_u64_le();
        let key = content.copy_to_bytes(key_size as usize);

        (key, content)
    }

    /// Get an [unsealed][Message] messag from this sealed message.
    pub fn unsealed(&self) -> Message<Bytes, Bytes> {
        let (key, body) = self.key_body();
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
            .field("key", &fmt_bytes(&key))
            .field("body", &fmt_bytes(&body))
            .finish()
    }
}

/// A key-body message pair.
///
/// Implementations for comparison and hash traits
/// use `AsRef<[u8]>`, due to this deserialized messages might
/// not be able to be compared. This does however allow messages to be compared
/// in more common circumstances.
///
/// The [`serialized`][Message::serialized] and [`deserialized`][Message::deserialized]
/// functions should be avoided when sending string-like types which implement `AsRef<[u8]>`.
#[derive(Debug, Clone, Copy, Default)]
pub struct Message<K, T> {
    /// Key of message.
    pub key: K,
    /// Body of message.
    pub body: T,
}

impl<K, T> Message<K, T> {
    /// Get a [sealed][SealedMessage] message from this message.
    pub fn sealed(&self) -> SealedMessage
    where
        K: AsRef<[u8]>,
        T: AsRef<[u8]>,
    {
        let Message { key, body } = self;
        let (key, body) = (key.as_ref(), body.as_ref());
        let mut content = BytesMut::new();
        content.put_u64_le(key.len() as u64);
        content.put_slice(key);
        content.put_slice(body);
        let content = Bytes::from(content);
        SealedMessage { content }
    }

    #[cfg(feature = "serde")]
    /// Get a [sealed][SealedMessage] by serializing the body of this message.
    ///
    /// # Errors
    /// If the message can't be serialized the [Serialize][SerializeMessageError::Serialize]
    /// variant is returned.
    pub fn serialized(&self) -> Result<SealedMessage, SerializeMessageError>
    where
        K: AsRef<[u8]>,
        T: ::serde::Serialize,
    {
        use ::bytes::BufMut;

        let Message { key, body } = self;
        let key = key.as_ref();
        let mut content = BytesMut::new();
        content.put_u64_le(key.len() as u64);
        content.put_slice(key);

        let mut ser = ::rmp_serde::Serializer::new(content.writer());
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
    pub fn deserialized<'t, V>(&'t self) -> Result<Message<&'t K, V>, DeserializeMessageError>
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

    /// Get a `Message<Bytes, Bytes>` with the same content as the current message.
    pub fn to_bytes(&self) -> Message<Bytes, Bytes>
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

    /// Get a message with a key and boyf of the `&[u8]` type.
    pub fn to_slices(&self) -> Message<&[u8], &[u8]>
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

    /// Get a `by_ref` message where the body is a string reference, if it is valid utf-8.
    pub fn to_utf8(&self) -> Option<Message<&K, &str>>
    where
        T: AsRef<[u8]>,
    {
        let Self { key, body } = self;
        let body = str::from_utf8(body.as_ref()).ok()?;
        Some(Message { key, body })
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

    #[cfg(feature = "serde")]
    /// Deserialize the body of this message.
    ///
    /// # Errors
    /// If the deserialization fails the error is forwarded.
    pub fn body_deserialized<'t, V>(&'t self) -> Result<V, DeserializeMessageError>
    where
        T: AsRef<[u8]>,
        V: ::serde::Deserialize<'t>,
    {
        ::rmp_serde::from_slice(self.body.as_ref()).map_err(DeserializeMessageError::Deserialize)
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

impl<K1, T1, K2, T2> PartialEq<Message<K2, T2>> for Message<K1, T1>
where
    K1: AsRef<[u8]>,
    T1: AsRef<[u8]>,
    K2: AsRef<[u8]>,
    T2: AsRef<[u8]>,
{
    fn eq(&self, other: &Message<K2, T2>) -> bool {
        let Message { key, body } = self.to_slices();
        let Message {
            key: other_key,
            body: other_body,
        } = other.to_slices();

        key == other_key && body == other_body
    }
}

impl<K, T> Eq for Message<K, T>
where
    K: AsRef<[u8]>,
    T: AsRef<[u8]>,
{
}

impl<K1, T1, K2, T2> PartialOrd<Message<K2, T2>> for Message<K1, T1>
where
    K1: AsRef<[u8]>,
    T1: AsRef<[u8]>,
    K2: AsRef<[u8]>,
    T2: AsRef<[u8]>,
{
    fn partial_cmp(&self, other: &Message<K2, T2>) -> Option<::core::cmp::Ordering> {
        Some(self.to_slices().cmp(&other.to_slices()))
    }
}

impl<K, T> Ord for Message<K, T>
where
    K: AsRef<[u8]>,
    T: AsRef<[u8]>,
{
    fn cmp(&self, other: &Self) -> core::cmp::Ordering {
        let Message { key, body } = self.to_slices();
        let Message {
            key: other_key,
            body: other_body,
        } = other.to_slices();
        key.cmp(other_key).then_with(|| body.cmp(other_body))
    }
}

impl<K, T> Hash for Message<K, T>
where
    K: AsRef<[u8]>,
    T: AsRef<[u8]>,
{
    fn hash<H: ::core::hash::Hasher>(&self, state: &mut H) {
        self.key.as_ref().hash(state);
        self.body.as_ref().hash(state);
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
