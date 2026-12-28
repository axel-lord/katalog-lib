//! Typestate builder for registering handlers.
//!
//! This module contains a mix of types used to define
//! the typestate builder.

use ::core::{fmt::Debug, marker::PhantomData};
use ::std::rc::Rc;

use ::bytes::Bytes;

#[cfg(all(feature = "serde", feature = "label"))]
use ::katalog_lib_label::Label;

use crate::{DispatcherBuilder, Sender, dispatcher::handler_fn::HandlerFn};

use self::private::*;

pub(crate) mod private {
    //! Implementation detail to seal classes.

    use ::core::marker::PhantomData;

    use ::bytes::Bytes;

    /// Private token.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    pub struct Token;

    /// Transform a message.
    ///
    /// # Sealed
    /// This trait is an implementation detail which is sealed
    /// to prevent implementation.
    pub trait Message {
        /// Type of the transformed message.
        type Output;

        #[doc(hidden)]
        fn transform(key: Bytes, message: Bytes, _token: Token) -> Option<Self::Output>;
    }

    /// Register has no response.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    pub struct ExpectsNoResponse {
        /// Prevent construction and size.
        _p: !,
    }

    /// Register will respond.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    pub struct ExpectsResponse {
        /// Prevent construction and size.
        _p: !,
    }

    /// handler will expect a key.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    pub struct ExpectsKey {
        /// Prevent construction and size.
        _p: !,
    }

    /// handler will not expect a key.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    pub struct ExpectsNoKey {
        /// Prevent construction and size.
        _p: !,
    }

    /// Register has no key.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    pub struct HasNoKey {
        /// Prevent construction.
        pub(crate) _p: (),
    }
    /// Builder has a key.
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
    pub struct HasKey {
        /// Key of builder. If none builder is a fallback builder.
        pub(crate) key: Option<Bytes>,
    }

    #[cfg(feature = "serde")]
    /// Create the message by deserializing the bytes.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    pub struct Deserialize<T> {
        /// Allow T. Disallow size.
        _p: (PhantomData<fn() -> T>, !),
    }

    #[cfg(feature = "serde")]
    impl<T> Message for Deserialize<T>
    where
        T: for<'de> ::serde::Deserialize<'de>,
    {
        type Output = T;

        fn transform(key: Bytes, message: Bytes, _token: Token) -> Option<Self::Output> {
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

        fn transform(_key: Bytes, message: Bytes, _token: Token) -> Option<Self::Output> {
            Some(message)
        }
    }

    /// Handler parameters
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    pub struct Handler<R, K> {
        /// Message transform.
        _p: PhantomData<fn() -> (R, K)>,
    }
}

/// Builder for registering handlers.
#[must_use]
#[derive(Debug)]
pub struct Register<'d, K, M, H> {
    /// Dispatcher builder.
    disp: &'d mut DispatcherBuilder,
    /// Key to register with.
    key: K,
    /// Message transform.
    _p: PhantomData<fn() -> (M, H)>,
}

/// Initial type-state of [Register].
pub(crate) type InitialRegister<
    'd,
    K1 = HasNoKey,
    M = ForwardBytes,
    R = ExpectsNoResponse,
    K2 = ExpectsNoKey,
> = Register<'d, K1, M, Handler<R, K2>>;

impl<'d, K, M, H> Register<'d, K, M, H> {
    /// Change the key.
    fn key_(self, key: Bytes) -> Register<'d, HasKey, M, H> {
        let Self {
            disp,
            key: _,
            _p: message,
        } = self;

        Register {
            disp,
            key: HasKey { key: Some(key) },
            _p: message,
        }
    }

    /// Set as fallback..
    fn fallback_(self) -> Register<'d, HasKey, M, H> {
        let Self {
            disp,
            key: _,
            _p: message,
        } = self;

        Register {
            disp,
            key: HasKey { key: None },
            _p: message,
        }
    }

    #[cfg(feature = "serde")]
    /// Change message of key.
    fn message_<T>(self) -> Register<'d, K, T, H> {
        let Self { disp, key, _p: _ } = self;
        Register {
            disp,
            key,
            _p: PhantomData,
        }
    }

    /// Change response of key.
    fn handler_<T>(self) -> Register<'d, K, M, T> {
        let Self { disp, key, _p: _ } = self;
        Register {
            disp,
            key,
            _p: PhantomData,
        }
    }
}

impl<'d> InitialRegister<'d> {
    /// Construct a new register instance.
    pub(crate) const fn new(disp: &'d mut DispatcherBuilder) -> Self {
        Self {
            disp,
            key: HasNoKey { _p: () },
            _p: PhantomData,
        }
    }
}

#[cfg(all(feature = "serde", feature = "label"))]
impl<'d, H> Register<'d, HasNoKey, ForwardBytes, H> {
    /// Set key from label and message type to deserialize to label target.
    pub fn label<L>(self) -> Register<'d, HasKey, Deserialize<L::Target>, H>
    where
        L: Label<&'static [u8]>,
        L::Target: for<'de> ::serde::Deserialize<'de>,
    {
        self.static_key(L::LABEL).message_()
    }

    /// Set key from label and message type to deserialize to label target.
    pub fn str_label<L>(self) -> Register<'d, HasKey, Deserialize<L::Target>, H>
    where
        L: Label<&'static str>,
        L::Target: for<'de> ::serde::Deserialize<'de>,
    {
        self.static_key(L::LABEL.as_bytes()).message_()
    }
}

impl<'d, M, H> Register<'d, HasNoKey, M, H> {
    /// Set a static key.
    pub fn static_key(self, key: &'static [u8]) -> Register<'d, HasKey, M, H> {
        self.key_(Bytes::from_static(key))
    }

    /// Set key.
    pub fn key(self, key: impl Into<Bytes>) -> Register<'d, HasKey, M, H> {
        self.key_(key.into())
    }

    /// Set as fallback handler.
    pub fn fallback(self) -> Register<'d, HasKey, M, H> {
        self.fallback_()
    }
}

#[cfg(feature = "serde")]
impl<'d, K, H> Register<'d, K, ForwardBytes, H> {
    /// Deserialize bytes to get message.
    pub fn deserialize_message<T>(self) -> Register<'d, K, Deserialize<T>, H>
    where
        T: for<'de> ::serde::Deserialize<'de>,
    {
        self.message_()
    }
}

impl<'d, K1, M, K2> Register<'d, K1, M, Handler<ExpectsNoResponse, K2>> {
    /// Registered handler expects a [Sender] to send
    /// a response to.
    pub fn expects_response(self) -> Register<'d, K1, M, Handler<ExpectsResponse, K2>> {
        self.handler_()
    }
}

impl<'d, K, M, R> Register<'d, K, M, Handler<R, ExpectsNoKey>> {
    /// Registered handler expects the message key as a parameter.
    pub fn expects_key(self) -> Register<'d, K, M, Handler<R, ExpectsKey>> {
        self.handler_()
    }
}

impl<'d, M> Register<'d, HasKey, M, Handler<ExpectsNoResponse, ExpectsNoKey>>
where
    M: Message,
{
    /// Assign a handler and finish registration.
    pub fn handler<H>(self, handler: H) -> InitialRegister<'d>
    where
        H: 'static + AsyncFn(M::Output),
    {
        let Self {
            key: HasKey { key },
            disp,
            ..
        } = self;
        let handler = Rc::new(handler);

        disp.insert_handler(
            key,
            HandlerFn::NoResponse(Rc::new(move |key, message| {
                let handler = Rc::clone(&handler);
                Box::pin(async move {
                    if let Some(message) = M::transform(key, message, private::Token) {
                        handler(message).await;
                    }
                })
            })),
        );

        InitialRegister::new(disp)
    }
}

impl<'d, M> Register<'d, HasKey, M, Handler<ExpectsNoResponse, ExpectsKey>>
where
    M: Message,
{
    /// Assign a handler and finish registration.
    ///
    /// The handler expects the message key as it's first argument.
    pub fn handler<H>(self, handler: H) -> InitialRegister<'d>
    where
        H: 'static + AsyncFn(Bytes, M::Output),
    {
        let Self {
            key: HasKey { key },
            disp,
            ..
        } = self;
        let handler = Rc::new(handler);

        disp.insert_handler(
            key,
            HandlerFn::NoResponse(Rc::new(move |key, message| {
                let handler = Rc::clone(&handler);
                Box::pin(async move {
                    if let Some(message) = M::transform(key.clone(), message, private::Token) {
                        handler(key, message).await;
                    }
                })
            })),
        );

        InitialRegister::new(disp)
    }
}

impl<'d, M> Register<'d, HasKey, M, Handler<ExpectsResponse, ExpectsNoKey>>
where
    M: Message,
{
    /// Assign a handler returning a response and finish registration.
    ///
    /// The handler expects a [Sender] as it's second argument.
    pub fn handler<H>(self, handler: H) -> InitialRegister<'d>
    where
        H: 'static + AsyncFn(M::Output, Sender),
    {
        let Self {
            key: HasKey { key },
            disp,
            ..
        } = self;
        let handler = Rc::new(handler);

        disp.insert_handler(
            key,
            HandlerFn::WithResponse(Rc::new(move |key, message, sender| {
                let handler = Rc::clone(&handler);
                let sender = Sender::new(sender);
                Box::pin(async move {
                    if let Some(message) = M::transform(key, message, private::Token) {
                        handler(message, sender).await;
                    }
                })
            })),
        );

        InitialRegister::new(disp)
    }
}

impl<'d, M> Register<'d, HasKey, M, Handler<ExpectsResponse, ExpectsKey>>
where
    M: Message,
{
    /// Assign a handler returning a response and finish registration.
    ///
    /// The handler expects the message key as it's first argument, and a [Sender] as it's third.
    pub fn handler<H>(self, handler: H) -> InitialRegister<'d>
    where
        H: 'static + AsyncFn(Bytes, M::Output, Sender),
    {
        let Self {
            key: HasKey { key },
            disp,
            ..
        } = self;
        let handler = Rc::new(handler);

        disp.insert_handler(
            key,
            HandlerFn::WithResponse(Rc::new(move |key, message, sender| {
                let handler = Rc::clone(&handler);
                let sender = Sender::new(sender);
                Box::pin(async move {
                    if let Some(message) = M::transform(key.clone(), message, private::Token) {
                        handler(key, message, sender).await;
                    }
                })
            })),
        );

        InitialRegister::new(disp)
    }
}
