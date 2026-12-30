//! Typestate builder for registering handlers.
//!
//! This module contains a mix of types used to define
//! the typestate builder.

use ::core::fmt::{self, Debug};
use ::std::{io::Write, rc::Rc};

use ::bytes::{BufMut, Bytes, BytesMut};

use crate::{
    DispatcherBuilder, Message, Sender, dispatcher::handler_fn::HandlerFn, message::SealedMessage,
};

use self::private::*;

pub(crate) mod private {
    //! Implementation detail to seal classes.

    use ::bytes::Bytes;

    /// Register has no response.
    #[derive(Debug)]
    pub struct ExpectsNoResponse {
        /// Prevent construction.
        pub(crate) _p: (),
    }

    /// Register will respond.
    #[derive(Debug)]
    pub struct ExpectsResponse {
        /// Prevent construction.
        pub(crate) _p: (),
    }

    /// Register is fallible and will respond by return type.
    #[derive(Debug)]
    pub struct FallibleResponse {
        /// Prevent construction.
        pub(crate) err_key: Bytes,
    }

    /// Register has no key.
    #[derive(Debug)]
    pub struct HasNoKey {
        /// Prevent construction.
        pub(crate) _p: (),
    }

    /// Builder has a key.
    #[derive(Debug)]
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
    response: R,
}

/// Initial type-state of [Register].
pub(crate) type InitialRegister<'d, K = HasNoKey, R = ExpectsNoResponse> = Register<'d, K, R>;

impl<'d, K, R> Register<'d, K, R> {
    /// Change the key.
    fn key_(self, key: Bytes) -> Register<'d, HasKey, R> {
        let Self {
            disp,
            key: _,
            response,
        } = self;

        Register {
            disp,
            key: HasKey { key: Some(key) },
            response,
        }
    }

    /// Set as fallback..
    fn fallback_(self) -> Register<'d, HasKey, R> {
        let Self {
            disp,
            key: _,
            response,
        } = self;

        Register {
            disp,
            key: HasKey { key: None },
            response,
        }
    }

    /// Change response of key.
    fn response_<T>(self, response: T) -> Register<'d, K, T> {
        let Self {
            disp,
            key,
            response: _,
        } = self;
        Register {
            disp,
            key,
            response,
        }
    }
}

impl<'d> InitialRegister<'d> {
    /// Construct a new register instance.
    pub(crate) const fn new(disp: &'d mut DispatcherBuilder) -> Self {
        Self {
            disp,
            key: HasNoKey { _p: () },
            response: ExpectsNoResponse { _p: () },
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
        self.response_(ExpectsResponse { _p: () })
    }

    /// Expects to respond using a fallible handler.
    ///
    /// `err_key` is the key of the response message to send on failure, the body will be the
    /// error message.
    ///
    /// If more complex interactions are desired use [`expects_response`][Register::expects_response]:
    pub fn fallible(self, err_key: impl Into< Bytes>) -> Register<'d, K, FallibleResponse> {
        self.response_(FallibleResponse { err_key: err_key.into() })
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

impl<'d> Register<'d, HasKey, FallibleResponse> {
    /// Assign a handler returning a response and finish registration.
    ///
    /// The handler expects a [Sender] as it's second argument.
    pub fn handler<H, E>(self, handler: H) -> InitialRegister<'d>
    where
        H: 'static + AsyncFn(Message<Bytes, Bytes>) -> Result<SealedMessage, E>,
        E: fmt::Display,
    {
        let Self {
            key: HasKey { key },
            response: FallibleResponse { err_key },
            disp,
            ..
        } = self;
        let handler = Rc::new(handler);

        disp.insert_handler(
            key,
            HandlerFn::WithResponse(Rc::new(move |key, body, sender| {
                let handler = Rc::clone(&handler);
                let sender = Sender::new(sender);
                let err_key = err_key.clone();
                Box::pin(async move {
                    let err = match handler(Message { key, body }).await {
                        Err(err) => err,
                        Ok(message) => {
                            if let Err(err) = sender.send(message) {
                                ::log::warn!("could not send response message\n{err}")
                            }
                            return;
                        }
                    };

                    let mut buf = BytesMut::new().writer();
                    _ = write!(buf, "{err:#}");

                    let key = &err_key;
                    let body = buf.into_inner();

                    let message = match (Message { key, body }.sealed()) {
                        Err(err) => {
                            ::log::error!("could not seal error response\n{err}");
                            return;
                        }
                        Ok(message) => message,
                    };

                    if let Err(err) = sender.send(message) {
                        ::log::warn!("could not send error reponse message\n{err}")
                    }
                })
            })),
        );

        InitialRegister::new(disp)
    }
}
