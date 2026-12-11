//! Dispatch incoming messages to handlers.

use ::core::fmt::Debug;
use ::std::sync::Arc;

use ::bytes::Bytes;
use ::rustc_hash::FxHashMap;
use ::smol::lock::RwLock;

use crate::{
    channel::OutgoingSender,
    dispatcher::{
        handler_fn::HandlerFn,
        register::{Finished, NoKey, NoResponse},
    },
};

mod handler_fn;
mod register;

pub use register::Register;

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
    pub async fn register<F>(&self, f: F)
    where
        F: for<'a> FnOnce(Register<'a, NoKey, Bytes, NoResponse>) -> Finished,
    {
        let mut handlers = self.handlers.write_arc().await;
        f(Register::new(&mut handlers));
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
