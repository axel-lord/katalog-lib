//! Typestate builder for registering handlers.
//!
//! This module contains a mix of types used to define
//! the typestate builder.

use ::core::{fmt::Debug, marker::PhantomData};
use ::std::rc::Rc;

use ::bytes::Bytes;
use ::katalog_lib_label::Label;

use crate::{Sender, dispatcher::handler_fn::HandlerFn};

mod private {
    //! Implementation detail to seal classes.

    /// Private token.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    pub struct Token;
}

/// Transform a message.
///
/// # Sealed
/// This trait is an implementation detail which is sealed
/// to prevent implementation.
pub trait Message {
    /// Type of the transformed message.
    type Output;

    #[doc(hidden)]
    fn transform(key: &Bytes, message: Bytes, _token: private::Token) -> Option<Self::Output>;
}

/// Register has no response.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NoResponse {
    /// Prevent construction and size.
    _p: !,
}

/// Register has no key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NoKey {
    /// Prevent construction.
    _p: (),
}

/// Registration is finished.
#[derive(Debug)]
#[must_use]
pub struct Finished {
    /// Key of handler to register.
    pub(super) key: Bytes,
    /// Handler to register.
    pub(super) handler: HandlerFn,
}

/// Builder has a key.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WithKey {
    /// Key of builder.
    key: Bytes,
}

/// Create the message by deserializing the bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Deserialize<T> {
    /// Allow T. Disallow size.
    _p: (PhantomData<fn() -> T>, !),
}

impl<T> Message for Deserialize<T>
where
    T: for<'de> ::serde::Deserialize<'de>,
{
    type Output = T;

    fn transform(key: &Bytes, message: Bytes, _token: private::Token) -> Option<Self::Output> {
        match ::rmp_serde::from_slice(&message) {
            Ok(message) => Some(message),
            Err(err) => {
                ::log::error!("could not deserialize message with key {key:?}\n{err}");
                None
            }
        }
    }
}

/// Forward bytes as message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ForwardBytes {
    /// Disallow size.
    _p: !,
}

impl Message for ForwardBytes {
    type Output = Bytes;

    fn transform(_key: &Bytes, message: Bytes, _token: private::Token) -> Option<Self::Output> {
        Some(message)
    }
}

/// Builder for registering handlers.
#[must_use]
#[derive(Debug)]
pub struct Register<K, M, R> {
    /// Key to register with.
    key: K,
    /// Message transform.
    _p: PhantomData<fn() -> (M, R)>,
}

/// Initial type-state of [Register].
pub(crate) type InitialRegister<K = NoKey, M = ForwardBytes, R = NoResponse> = Register<K, M, R>;

impl<K, M, R> Register<K, M, R> {
    /// Change the key.
    fn key_(self, key: Bytes) -> Register<WithKey, M, R> {
        let Self {
            key: _,
            _p: message,
        } = self;

        Register {
            key: WithKey { key },
            _p: message,
        }
    }

    /// Change message of key.
    fn message_<T>(self) -> Register<K, T, R> {
        let Self { key, _p: _ } = self;
        Register {
            key,
            _p: PhantomData,
        }
    }
}

impl InitialRegister {
    /// Construct a new register instance.
    pub(crate) const fn new() -> Self {
        Self {
            key: NoKey { _p: () },
            _p: PhantomData,
        }
    }
}

impl<R> Register<NoKey, ForwardBytes, R> {
    /// Set key from label and message type to deserialize to label target.
    pub fn label<L>(self) -> Register<WithKey, Deserialize<L::Target>, R>
    where
        L: Label<&'static [u8]>,
        L::Target: for<'de> ::serde::Deserialize<'de>,
    {
        self.static_key(L::LABEL).message_()
    }

    /// Set key from label and message type to deserialize to label target.
    pub fn str_label<L>(self) -> Register<WithKey, Deserialize<L::Target>, R>
    where
        L: Label<&'static str>,
        L::Target: for<'de> ::serde::Deserialize<'de>,
    {
        self.static_key(L::LABEL.as_bytes()).message_()
    }
}

impl<M, R> Register<NoKey, M, R> {
    /// Set a static key.
    pub fn static_key(self, key: &'static [u8]) -> Register<WithKey, M, R> {
        self.key_(Bytes::from_static(key))
    }

    /// Set key.
    pub fn key(self, key: impl Into<Bytes>) -> Register<WithKey, M, R> {
        self.key_(key.into())
    }
}

impl<K, R> Register<K, ForwardBytes, R> {
    /// Deserialize bytes to get message.
    pub fn deserialize_message<T>(self) -> Register<K, Deserialize<T>, R>
    where
        T: for<'de> ::serde::Deserialize<'de>,
    {
        self.message_()
    }
}

impl<M> Register<WithKey, M, NoResponse>
where
    M: Message,
{
    /// Assign a handler and finish registration.
    pub fn handler<H>(self, handler: H) -> Finished
    where
        H: 'static + AsyncFn(M::Output),
    {
        let Self {
            key: WithKey { key },
            ..
        } = self;
        let handler = Rc::new(handler);

        Finished {
            key: key.clone(),
            handler: HandlerFn::NoResponse(Rc::new(move |message| {
                let handler = Rc::clone(&handler);
                let key = key.clone();
                Box::pin(async move {
                    if let Some(message) = M::transform(&key, message, private::Token) {
                        handler(message).await;
                    }
                })
            })),
        }
    }

    /// Assign a handler returning a response.
    pub fn handler_with_response<H>(self, handler: H) -> Finished
    where
        H: 'static + AsyncFn(M::Output, Sender),
    {
        let Self {
            key: WithKey { key },
            ..
        } = self;
        let handler = Rc::new(handler);

        Finished {
            key: key.clone(),
            handler: HandlerFn::WithResponse(Rc::new(move |message, sender| {
                let handler = Rc::clone(&handler);
                let sender = Sender::new(sender);
                let key = key.clone();
                Box::pin(async move {
                    if let Some(message) = M::transform(&key, message, private::Token) {
                        handler(message, sender).await;
                    }
                })
            })),
        }
    }
}
