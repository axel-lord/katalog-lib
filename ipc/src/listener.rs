//! Listyner for ipc connections.

use crate::{channel::OutgoingSender, dispatcher::Dispatcher};

/// Listener used to coordinate ipc.
#[derive(Debug)]
pub struct IpcListener {
    dispatcher: Dispatcher,
    outgoing: OutgoingSender,
}
