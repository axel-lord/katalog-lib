//! Handler function impls.

use ::core::{fmt::Debug, pin::Pin};
use ::std::rc::Rc;

use ::bytes::Bytes;
use ::futures_lite::{FutureExt, future::BoxedLocal};

use crate::channel::OutgoingSender;

/// Handler function not expecting to respond.
type NoResponseHandlerFn = Rc<dyn 'static + Fn(Bytes, Bytes) -> BoxedLocal<()>>;

/// Handler function expecting to respond in some way.
type WithResponseHandlerFn = Rc<dyn 'static + Fn(Bytes, Bytes, OutgoingSender) -> BoxedLocal<()>>;

/// Dispatch handler.
#[derive(Clone)]
pub(crate) enum HandlerFn {
    /// Handler does not expect to respond.
    NoResponse(NoResponseHandlerFn),
    /// Handler expects responding.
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
pub(crate) struct BoundHandlerFn {
    /// Key of the handler.
    key: Bytes,
    /// Message.
    message: Bytes,
    /// Bound handler function.
    handler_fn: HandlerFn,
}

impl BoundHandlerFn {
    /// Get a future handling the bound message
    pub(crate) fn handle(self, sender: OutgoingSender) -> HandleMessageFuture {
        let Self {
            key,
            message,
            handler_fn,
        } = self;
        HandleMessageFuture::new(
            key.clone(),
            match handler_fn {
                HandlerFn::NoResponse(handler) => handler(key, message),
                HandlerFn::WithResponse(handler) => handler(key, message, sender),
            },
        )
    }

    /// Get a future handling the bound message, returning [None] if a sender is required.
    #[expect(dead_code)]
    pub(crate) fn handle_no_sender(self) -> Option<HandleMessageFuture> {
        let Self {
            key,
            message,
            handler_fn,
        } = self;
        Some(HandleMessageFuture::new(
            key.clone(),
            match handler_fn {
                HandlerFn::NoResponse(handler) => handler(key, message),
                HandlerFn::WithResponse(_) => return None,
            },
        ))
    }
}

/// Future handling a message.
pub(crate) struct HandleMessageFuture {
    /// Key of handler.
    key: Bytes,
    /// Wrapped future.
    future: BoxedLocal<()>,
}

impl HandleMessageFuture {
    /// Construct a new instance.
    fn new(key: Bytes, future: BoxedLocal<()>) -> Self {
        Self { key, future }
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
