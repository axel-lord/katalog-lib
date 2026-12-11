//! Handler function impls.

use ::core::fmt::Debug;
use ::std::sync::Arc;

use ::bytes::Bytes;

use crate::channel::{OutgoingSender, WeakOutgoingSender};

/// Handler function not expecting to respond.
type NoResponseHandlerFn = Arc<dyn 'static + Fn(Bytes) -> Box<dyn Future<Output = ()>>>;

/// Handler function expecting to respond in some way.
type WithResponseHandlerFn =
    Arc<dyn 'static + Fn(Bytes, OutgoingSender) -> Box<dyn Future<Output = ()>>>;

/// Dispatch handler.
#[derive(Clone)]
pub enum HandlerFn {
    /// Handler does not expect to respond.
    NoResponse(NoResponseHandlerFn),
    /// Handler expects responding.
    WithResponse(WithResponseHandlerFn),
}

impl HandlerFn {
    /// Bind handler function to arguments.
    pub fn bind(self, message: Bytes, sender: &OutgoingSender) -> BoundHandlerFn {
        match self {
            HandlerFn::NoResponse(handler) => BoundHandlerFn::NoResponse { handler, message },
            HandlerFn::WithResponse(handler) => {
                let sender = sender.clone();
                BoundHandlerFn::WithResponse {
                    handler,
                    message,
                    sender,
                }
            }
        }
    }

    /// Bind handler function to arguments, upgrading the [WeakOutgoingSender] if needed.
    /// If it cannot be upgraded [None] is returned.
    pub fn bind_weak_sender(
        self,
        message: Bytes,
        sender: &WeakOutgoingSender,
    ) -> Option<BoundHandlerFn> {
        Some(match self {
            HandlerFn::NoResponse(handler) => BoundHandlerFn::NoResponse { handler, message },
            HandlerFn::WithResponse(handler) => {
                let sender = sender.clone();
                let sender = WeakOutgoingSender::upgrade(sender)?;
                BoundHandlerFn::WithResponse {
                    handler,
                    message,
                    sender,
                }
            }
        })
    }

    /// Bind handler function to arguments, returning [None] if an [OutgoingSender] is
    /// required.
    pub fn bind_no_sender(self, message: Bytes) -> Option<BoundHandlerFn> {
        match self {
            HandlerFn::NoResponse(handler) => Some(BoundHandlerFn::NoResponse { handler, message }),
            HandlerFn::WithResponse(_handler) => None,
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

/// Handler function with bound arguments.
pub enum BoundHandlerFn {
    /// Handler does not expect to respond.
    NoResponse {
        /// Handler function.
        handler: NoResponseHandlerFn,
        /// Message to handle.
        message: Bytes,
    },
    /// Handler expects responding.
    WithResponse {
        /// Handler function.
        handler: WithResponseHandlerFn,
        /// Message to handle.
        message: Bytes,
        /// Sender to use for response.
        sender: OutgoingSender,
    },
}

impl BoundHandlerFn {}

impl Debug for BoundHandlerFn {
    fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
        match self {
            Self::NoResponse {
                handler: _,
                message,
            } => f
                .debug_struct("NoResponse")
                .field("message", message)
                .finish_non_exhaustive(),
            Self::WithResponse {
                handler: _,
                message,
                sender,
            } => f
                .debug_struct("WithResponse")
                .field("message", message)
                .field("sender", sender)
                .finish_non_exhaustive(),
        }
    }
}
