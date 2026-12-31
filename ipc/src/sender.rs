//! [Sender] impl

use crate::{
    channel::{Outgoing, OutgoingSender},
    message::SealedMessage,
};

/// Error which may occurr when sending byte messages.
#[derive(Debug, ::thiserror::Error)]
pub enum SendError {
    /// No receiver was available.
    #[error("no receiver available for message")]
    Disconnected(SealedMessage),
}

/// Sender used to send messages on a channel.
#[derive(Debug, Clone)]
pub struct Sender {
    /// Inner sender.
    tx: OutgoingSender,
}

impl Sender {
    /// Create a new sender.
    pub(crate) const fn new(tx: OutgoingSender) -> Self {
        Self { tx }
    }

    /// Send a message through the ipc channel.
    ///
    /// # Errors
    /// If the message is malformed, or the channel has been closed.
    pub fn send(&self, message: SealedMessage) -> Result<(), SendError> {
        self.tx
            .send_raw(Outgoing::Message(message.clone()))
            .map_err(|_| SendError::Disconnected(message))
    }
}
