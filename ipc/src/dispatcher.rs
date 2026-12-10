//! Dispatch incoming messages to handlers.

use ::core::fmt::Debug;
use ::std::sync::Arc;

use ::bytes::Bytes;
use ::rustc_hash::FxHashMap;
use ::smol::lock::RwLock;

use crate::channel::{OutgoingSender, WeakOutgoingSender};

/// Handler function not expecting to respond.
type NoResponseHandlerFn = Arc<dyn 'static + Fn(Bytes) -> Box<dyn Future<Output = ()>>>;

/// Handler function expecting to respond in some way.
type WithResponseHandlerFn =
    Arc<dyn 'static + Fn(Bytes, OutgoingSender) -> Box<dyn Future<Output = ()>>>;

/// Dispatch handler.
#[derive(Clone)]
enum HandlerFn {
    /// Handler does not expect to respond.
    NoResponse(NoResponseHandlerFn),
    /// Handler expects responding.
    WithResponse(WithResponseHandlerFn),
}

impl HandlerFn {
    /// Bind handler function to arguments.
    fn bind(self, message: Bytes, sender: &OutgoingSender) -> BoundHandlerFn {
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
    fn bind_weak_sender(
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
    fn bind_no_sender(self, message: Bytes) -> Option<BoundHandlerFn> {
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
enum BoundHandlerFn {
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

impl BoundHandlerFn {

}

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

/// Error returned when a message cannot be dispatched.
#[derive(::thiserror::Error)]
#[error("could not find dipatcher with key {key:?}")]
pub struct MissingDispatcherError {
    /// Key of the missing dispatcher.
    pub key: Bytes,
    /// Message which could not be sent.
    pub message: Bytes,
}

impl Debug for MissingDispatcherError {
    fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
        f.debug_struct("MissingDispatcherError")
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

/// Dispatcher for incoming messages.
///
/// Internally the dispatcher uses reference counting, and
/// is as such cheap to clone, however this also means any
/// updates to the available handlers will be reflected in
/// all clones.
#[derive(Clone)]
pub struct Dispatcher {
    /// Registered handlers for dispatcher.
    handlers: Arc<RwLock<FxHashMap<Bytes, HandlerFn>>>,
}

#[expect(clippy::future_not_send, reason = "futures hold locks")]
impl Dispatcher {
    /// Register a handler.
    ///
    /// If a response is expected see [register_responding][Self::register_responding]
    /// or [register_advanced][Self::register_advanced]
    ///
    /// If a handler with the given key exists
    /// it will be replaced.
    pub async fn register(&self, key: Bytes, handler: impl 'static + AsyncFn(Bytes)) {
        let mut handlers = self.handlers.write_arc().await;
        let handler = Arc::new(handler);
        handlers.insert(
            key,
            HandlerFn::NoResponse(Arc::new(move |message| {
                let handler = Arc::clone(&handler);
                Box::new(async move { handler(message).await })
            })),
        );
    }

    /// Register a handler which should return a response.
    ///
    /// The handler will run even if no method of response is available
    /// at dispatch. For more advanced usage see [register_advanced][Self::register_advanced].
    ///
    /// If a handler with the given key exists
    /// it will be replaced.
    pub async fn register_responding(
        &self,
        key: Bytes,
        handler: impl 'static + AsyncFn(Bytes) -> Bytes,
    ) {
        self.register_advanced(key.clone(), async move |message, sender| {
            let response = handler(message).await;
            if sender.send(response).await.is_err() {
                ::log::error!("failed to send response for {key:?}")
            }
        })
        .await
    }

    /// Register a handler which should return a response.
    ///
    /// The async closure is given a [WeakOutgoingSender] to upgrade and
    /// send the response to.
    ///
    /// If a handler with the given key exists
    /// it will be replaced.
    pub async fn register_advanced(
        &self,
        key: Bytes,
        handler: impl 'static + AsyncFn(Bytes, OutgoingSender),
    ) {
        let mut handlers = self.handlers.write_arc().await;
        let handler = Arc::new(handler);
        handlers.insert(
            key,
            HandlerFn::WithResponse(Arc::new(move |message, sender| {
                let handler = Arc::clone(&handler);
                Box::new(async move { handler(message, sender).await })
            })),
        );
    }

    /// Remove a handler from the dispatcher.
    ///
    /// If the handler was registered `true` is returned,
    /// otherwise `false` is returned.
    pub async fn remove(&self, key: &[u8]) -> bool {
        let mut handlers = self.handlers.write_arc().await;
        handlers.remove(key).is_some()
    }

    /// Returns `true` if a handler for the given key is registered,
    /// otherwise `false`.
    pub async fn has_handler(&self, key: &[u8]) -> bool {
        let handlers = self.handlers.read_arc().await;
        handlers.contains_key(key)
    }

    /// Dispatch a handler for a message.
    ///
    /// The resulting handler is the future in the [`Ok`] variant
    /// of the returned [`Result`], in order to run the handler it
    /// has to be awaited.
    ///
    /// # Errors
    /// If no handler with the given key is managed by this dispatcher.
    pub async fn dispatch(
        &self,
        key: Bytes,
        message: Bytes,
        sender: OutgoingSender,
    ) -> Result<impl Future<Output = ()>, MissingDispatcherError> {
        let handler = {
            let handlers = self.handlers.read_arc().await;
            let Some(handler) = handlers.get(&key) else {
                return Err(MissingDispatcherError { key, message });
            };
            handler.clone()
        };

        Ok(async move {
            match handler {
                HandlerFn::NoResponse(handler) => Box::into_pin(handler(message)).await,
                HandlerFn::WithResponse(handler) => Box::into_pin(handler(message, sender)).await,
            }
        })
    }
}

impl Debug for Dispatcher {
    fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
        f.debug_struct("Dispatcher")
            .field(
                "handlers",
                &::core::fmt::from_fn(|f| {
                    if let Some(handlers) = self.handlers.try_read() {
                        f.debug_set().entries(handlers.keys()).finish()
                    } else {
                        f.write_str("<could not aquire lock>")
                    }
                }),
            )
            .finish()
    }
}
