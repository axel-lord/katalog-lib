//! Typestate builder for registering handlers.
//!
//! This module contains a mix of types used to define
//! the typestate builder.

use ::core::{fmt::Debug, marker::PhantomData};
use ::std::rc::Rc;

use ::bytes::Bytes;

use crate::{DispatcherBuilder, Message, Sender, dispatcher::handler_fn::HandlerFn};

use self::private::*;

pub(crate) mod private {
    //! Implementation detail to seal classes.

    use ::bytes::Bytes;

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
}

/// Builder for registering handlers.
#[must_use]
#[derive(Debug)]
pub struct Register<'d, K, R> {
    /// Dispatcher builder.
    disp: &'d mut DispatcherBuilder,
    /// Key to register with.
    key: K,
    /// Message transform.
    _p: PhantomData<fn() -> R>,
}

/// Initial type-state of [Register].
pub(crate) type InitialRegister<'d, K = HasNoKey, R = ExpectsNoResponse> = Register<'d, K, R>;

impl<'d, K, R> Register<'d, K, R> {
    /// Change the key.
    fn key_(self, key: Bytes) -> Register<'d, HasKey, R> {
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
    fn fallback_(self) -> Register<'d, HasKey, R> {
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

    /// Change response of key.
    fn handler_<T>(self) -> Register<'d, K, T> {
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

impl<'d, R> Register<'d, HasNoKey, R> {
    /// Set a static key.
    pub fn static_key(self, key: &'static [u8]) -> Register<'d, HasKey, R> {
        self.key_(Bytes::from_static(key))
    }

    /// Set key.
    pub fn key(self, key: impl Into<Bytes>) -> Register<'d, HasKey, R> {
        self.key_(key.into())
    }

    /// Set as fallback handler.
    pub fn fallback(self) -> Register<'d, HasKey, R> {
        self.fallback_()
    }
}

impl<'d, K> Register<'d, K, ExpectsNoResponse> {
    /// Registered handler expects a [Sender] to send
    /// a response to.
    pub fn expects_response(self) -> Register<'d, K, ExpectsResponse> {
        self.handler_()
    }
}

impl<'d> Register<'d, HasKey, ExpectsNoResponse> {
    /// Assign a handler and finish registration.
    pub fn handler<H>(self, handler: H) -> InitialRegister<'d>
    where
        H: 'static + AsyncFn(Message<Bytes, Bytes>),
    {
        let Self {
            key: HasKey { key },
            disp,
            ..
        } = self;
        let handler = Rc::new(handler);

        disp.insert_handler(
            key,
            HandlerFn::NoResponse(Rc::new(move |key, body| {
                let handler = Rc::clone(&handler);
                Box::pin(async move { handler(Message { key, body }).await })
            })),
        );

        InitialRegister::new(disp)
    }
}

impl<'d> Register<'d, HasKey, ExpectsResponse> {
    /// Assign a handler returning a response and finish registration.
    ///
    /// The handler expects a [Sender] as it's second argument.
    pub fn handler<H>(self, handler: H) -> InitialRegister<'d>
    where
        H: 'static + AsyncFn(Message<Bytes, Bytes>, Sender),
    {
        let Self {
            key: HasKey { key },
            disp,
            ..
        } = self;
        let handler = Rc::new(handler);

        disp.insert_handler(
            key,
            HandlerFn::WithResponse(Rc::new(move |key, body, sender| {
                let handler = Rc::clone(&handler);
                let sender = Sender::new(sender);
                Box::pin(async move { handler(Message { key, body }, sender).await })
            })),
        );

        InitialRegister::new(disp)
    }
}
