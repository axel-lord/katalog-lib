//! Non sync/send version of common threading apis, for use in async code.
#![no_std]

pub use crate::{
    deque::Deque,
    lock::{Lock, LockGuard, LockGuardRc},
    oneshot_channel::{LocalOneshotReceiver, LocalOneshotSender, local_oneshot_channel},
    rw_lock::{ReadGuard, RwLock, WriteGuard},
    shared_deque::{SharedDeque, WeakDeque},
    waker_set::{WakerId, WakerSet},
};

pub mod futures {
    //! Futures returned by various functions are exposed in this module
    //! to avoid cluttering the top-level module.
    //!
    //! The exception to this is [LocalOneshotReceiver][crate::LocalOneshotReceiver] as it
    //! exists as an end of the channel in addition to being a future.

    pub use crate::{
        deque::{PopBack, PopFront},
        lock::{Aquire, AquireRc},
        rw_lock::{AquireRead, AquireWrite},
        shared_deque::{WeakPopBack, WeakPopFront},
    };
}

mod deque;
mod lock;
mod oneshot_channel;
mod rw_lock;
mod shared_deque;
mod waker_set;

extern crate alloc;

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
