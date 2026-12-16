//! Typestate builder for registering handlers.
//!
//! This module contains a mix of types used to define
//! the typestate builder.

use ::core::{fmt::Debug, marker::PhantomData};
use ::std::sync::Arc;

use ::bytes::Bytes;
use ::katalog_lib_label::Label;
use ::rustc_hash::FxHashMap;

use crate::dispatcher::handler_fn::HandlerFn;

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
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Finished {
    /// Prevent construction.
    _p: (),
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
pub struct Register<'d, K, M, R> {
    /// Dispatcher to register to.
    dispatcher: &'d mut FxHashMap<Bytes, HandlerFn>,
    /// Key to register with.
    key: K,
    /// Message transform.
    _p: PhantomData<fn() -> (M, R)>,
}

/// Initial type-state of [Register].
pub(crate) type InitialRegister<'d> = Register<'d, NoKey, ForwardBytes, NoResponse>;

impl<'d, K, M, R> Register<'d, K, M, R> {
    /// Change the key.
    fn key_(self, key: Bytes) -> Register<'d, WithKey, M, R> {
        let Self {
            dispatcher,
            key: _,
            _p: message,
        } = self;

        Register {
            dispatcher,
            key: WithKey { key },
            _p: message,
        }
    }

    /// Change message of key.
    fn message_<T>(self) -> Register<'d, K, T, R> {
        let Self {
            dispatcher,
            key,
            _p: _,
        } = self;
        Register {
            dispatcher,
            key,
            _p: PhantomData,
        }
    }
}

impl<'d> InitialRegister<'d> {
    /// Construct a new register instance.
    pub(crate) const fn new(dispatcher: &'d mut FxHashMap<Bytes, HandlerFn>) -> Self {
        Self {
            dispatcher,
            key: NoKey { _p: () },
            _p: PhantomData,
        }
    }
}

impl<'d, R> Register<'d, NoKey, ForwardBytes, R> {
    /// Set key from label and message type to deserialize to label target.
    pub fn label<L>(self) -> Register<'d, WithKey, Deserialize<L::Target>, R>
    where
        L: Label<&'static str>,
        L::Target: for<'de> ::serde::Deserialize<'de>,
    {
        self.static_key(L::LABEL).message_()
    }
}

impl<'d, M, R> Register<'d, NoKey, M, R> {
    /// Set a static string for key.
    pub fn static_key(self, key: &'static str) -> Register<'d, WithKey, M, R> {
        self.key_(Bytes::from_static(key.as_bytes()))
    }

    /// Set key.
    pub fn key(self, key: impl Into<Bytes>) -> Register<'d, WithKey, M, R> {
        self.key_(key.into())
    }
}

impl<'d, K, R> Register<'d, K, ForwardBytes, R> {
    /// Deserialize bytes to get message.
    pub fn deserialize_message<T>(self) -> Register<'d, K, Deserialize<T>, R>
    where
        T: for<'de> ::serde::Deserialize<'de>,
    {
        self.message_()
    }
}

impl<'d, M> Register<'d, WithKey, M, NoResponse>
where
    M: Message,
{
    /// Assign a handler and finish registration.
    pub fn handler<H>(self, handler: H) -> Finished
    where
        H: 'static + AsyncFn(M::Output),
    {
        let Self {
            dispatcher,
            key: WithKey { key },
            ..
        } = self;
        let handler = Arc::new(handler);
        dispatcher.insert(
            key.clone(),
            HandlerFn::NoResponse(Arc::new(move |message| {
                let handler = Arc::clone(&handler);
                let key = key.clone();
                Box::new(async move {
                    if let Some(message) = M::transform(&key, message, private::Token) {
                        handler(message).await;
                    }
                })
            })),
        );

        Finished { _p: () }
    }
}
