//! Non sync/send version of common threading apis, for use in async code.

pub use crate::{
    deque::{Deque, PopFront},
    lock::{Aquire, AquireRc, Lock, LockGuard, LockGuardRc},
    oneshot_channel::{LocalOneshotReceiver, LocalOneshotSender, local_oneshot_channel},
    waker_set::{WakerId, WakerSet},
};

mod deque;
mod lock;
mod oneshot_channel;
mod waker_set;

/// perform an action with the contents of a cell.
fn with_cell_value<F, T, V>(cell_ref: &::core::cell::Cell<V>, f: F) -> T
where
    F: for<'a> FnOnce(&'a mut V) -> T,
    V: Default,
{
    let mut value = cell_ref.take();
    let result = f(&mut value);
    cell_ref.set(value);
    result
}
