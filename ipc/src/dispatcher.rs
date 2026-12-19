//! Dispatch incoming messages to handlers.

use ::core::fmt::Debug;
use ::std::sync::Arc;

use ::async_lock::RwLock;
use ::bytes::Bytes;
use ::rustc_hash::FxHashMap;

use crate::{
    channel::OutgoingSender,
    dispatcher::{handler_fn::HandlerFn, register::InitialRegister},
    util::{KeyExtractionError, extract_key_message},
};

mod handler_fn;
pub mod register;

pub use handler_fn::{BoundHandlerFn, HandleMessageFuture};

/// Error returned when a message cannot be dispatched due to a handler for it's key not being
/// registered.
#[derive(::thiserror::Error)]
#[error("could not find dipatcher with key {key:?}")]
pub struct MissingHandlerError {
    /// Key of the missing handler.
    pub key: Bytes,
    /// Message which could not be sent.
    pub message: Bytes,
}

impl Debug for MissingHandlerError {
    fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
        f.debug_struct("MissingHandlerError")
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

/// Error returned when dispatch fails.
#[derive(Debug, ::thiserror::Error)]
pub enum DispatchError {
    /// No handler could be found for the given key.
    #[error(transparent)]
    MissingDisopatcher(#[from] MissingHandlerError),
    /// The key could not be extracted.
    #[error(transparent)]
    KeyExtraction(#[from] KeyExtractionError),
}

/// Dispatcher for incoming messages.
///
/// Internally the dispatcher uses reference counting, and
/// is as such cheap to clone, however this also means any
/// updates to the available handlers will be reflected in
/// all clones.
#[derive(Clone, Default)]
pub struct Dispatcher {
    /// Registered handlers for dispatcher.
    handlers: Arc<RwLock<FxHashMap<Bytes, HandlerFn>>>,
}

impl Dispatcher {
    /// Register a handler.
    pub async fn register<F>(&self, f: F)
    where
        F: for<'a> FnOnce(InitialRegister<'a>) -> register::Finished,
    {
        let mut handlers = self.handlers.write_arc().await;
        f(InitialRegister::new(&mut handlers));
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

    /// Get handler with the given key.
    async fn get_handler(
        &self,
        key: Bytes,
        message: Bytes,
    ) -> Result<(HandlerFn, Bytes), MissingHandlerError> {
        let handlers = self.handlers.read_arc().await;
        let Some(handler) = handlers.get(&key) else {
            return Err(MissingHandlerError { key, message });
        };
        Ok((handler.clone(), message))
    }

    /// Dispatch a [BoundHandlerFn] by reading the key and content from `message`.
    ///
    /// # Errors
    /// If the key of the message can't be extracted.
    /// Or if no dispatcher exists for the key of the message.
    pub async fn dispatch(&self, message: Bytes) -> Result<BoundHandlerFn, DispatchError> {
        let (key, message) = extract_key_message(message)?;
        let (handler, message) = self.get_handler(key.clone(), message).await?;
        Ok(handler.bind(key, message))
    }

    /// Dispatch a handler for a message.
    ///
    /// The resulting handler is the future in the [`Ok`] variant
    /// of the returned [`Result`], in order to run the handler it
    /// has to be awaited.
    ///
    /// # Errors
    /// If no handler with the given key is managed by this dispatcher.
    pub async fn dispatch_(
        &self,
        key: Bytes,
        message: Bytes,
        sender: OutgoingSender,
    ) -> Result<impl Future<Output = ()>, MissingHandlerError> {
        let handler = {
            let handlers = self.handlers.read_arc().await;
            let Some(handler) = handlers.get(&key) else {
                return Err(MissingHandlerError { key, message });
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
