//! Handler function impls.

use ::core::{fmt::Debug, pin::Pin};
use ::std::sync::Arc;

use ::bytes::Bytes;
use ::smol::future::FutureExt;

use crate::channel::{OutgoingSender, WeakOutgoingSender};

/// Handler function not expecting to respond.
type NoResponseHandlerFn = Arc<dyn 'static + Fn(Bytes) -> Box<dyn Future<Output = ()>>>;

/// Handler function expecting to respond in some way.
type WithResponseHandlerFn =
    Arc<dyn 'static + Fn(Bytes, OutgoingSender) -> Box<dyn Future<Output = ()>>>;

/// Dispatch handler.
#[derive(Clone)]
pub(crate) enum HandlerFn {
    /// Handler does not expect to respond.
    NoResponse(NoResponseHandlerFn),
    /// Handler expects responding.
    #[expect(dead_code, reason = "handlers with responses not yet constructable")]
    WithResponse(WithResponseHandlerFn),
}

impl HandlerFn {
    /// Bind handler function to a message.
    pub(crate) const fn bind(self, key: Bytes, message: Bytes) -> BoundHandlerFn {
        BoundHandlerFn {
            handler_fn: self,
            key,
            message,
        }
    }
}

impl Debug for HandlerFn {
    fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
        match self {
            Self::NoResponse(_) => f.debug_tuple("NoResponse").finish_non_exhaustive(),
            Self::WithResponse(_) => f.debug_tuple("WithResponse").finish_non_exhaustive(),
        }
    }
}

/// A handler function bound to a message.
#[derive(Debug, Clone)]
pub struct BoundHandlerFn {
    /// Key of the handler.
    key: Bytes,
    /// Message.
    message: Bytes,
    /// Bound handler function.
    handler_fn: HandlerFn,
}

impl BoundHandlerFn {
    /// Get a future handling the bound message.
    pub fn handle(self, sender: &OutgoingSender) -> HandleMessageFuture {
        let Self {
            handler_fn,
            message,
            key,
        } = self;
        HandleMessageFuture::new(
            key,
            match handler_fn {
                HandlerFn::NoResponse(handler) => handler(message),
                HandlerFn::WithResponse(handler) => {
                    let sender = sender.clone();
                    handler(message, sender)
                }
            },
        )
    }

    /// Get a future handling the bound message, attempting to upgrade
    /// the sender if needed.
    pub fn handle_weak_sender(self, sender: &WeakOutgoingSender) -> Option<HandleMessageFuture> {
        let Self {
            key,
            message,
            handler_fn,
        } = self;
        Some(HandleMessageFuture::new(
            key,
            match handler_fn {
                HandlerFn::NoResponse(handler) => handler(message),
                HandlerFn::WithResponse(handler) => handler(message, sender.clone().upgrade()?),
            },
        ))
    }

    /// Get a future handling the bound message, returning [None] if a sender is required.
    pub fn handle_no_sender(self) -> Option<HandleMessageFuture> {
        let Self {
            key,
            message,
            handler_fn,
        } = self;
        Some(HandleMessageFuture::new(
            key,
            match handler_fn {
                HandlerFn::NoResponse(handler) => handler(message),
                HandlerFn::WithResponse(_) => return None,
            },
        ))
    }
}

/// Future handling a message.
pub struct HandleMessageFuture {
    /// Key of handler.
    key: Bytes,
    /// Wrapped future.
    future: Pin<Box<dyn Future<Output = ()>>>,
}

impl HandleMessageFuture {
    /// Construct a new instance.
    fn new(key: Bytes, future: Box<dyn Future<Output = ()>>) -> Self {
        Self {
            key,
            future: Box::into_pin(future),
        }
    }
}

impl Future for HandleMessageFuture {
    type Output = ();

    fn poll(
        mut self: Pin<&mut Self>,
        cx: &mut ::core::task::Context<'_>,
    ) -> ::core::task::Poll<Self::Output> {
        self.future.poll(cx)
    }
}

impl Debug for HandleMessageFuture {
    fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
        f.debug_struct("HandleMessageFuture")
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}
