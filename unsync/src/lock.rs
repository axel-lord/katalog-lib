//! Non send/sync lock for async use.

use ::core::{
    cell::{RefCell, RefMut},
    fmt::Debug,
    ops::{Deref, DerefMut},
    pin::Pin,
    task::{Context, Poll},
};

use crate::{WakerId, WakerSet};

/// A non-parallell mutex.
#[derive(Debug)]
pub struct Lock<T> {
    /// Locked value.
    inner: RefCell<T>,
    /// Wakers for waiting locks.
    wakers: WakerSet,
}

impl<T> Lock<T> {
    /// Construct a new lock guarding `value`.
    pub const fn new(value: T) -> Self {
        Self {
            inner: RefCell::new(value),
            wakers: WakerSet::new(),
        }
    }

    /// Get a [Future] waiting for the lock.
    pub const fn lock(&self) -> Aquire<'_, T> {
        Aquire {
            lock: self,
            id: WakerId::new(),
        }
    }

    /// Get a [LockGuard] if the lock is not currently locked.
    pub fn try_lock(&self) -> Option<LockGuard<'_, T>> {
        self.inner.try_borrow_mut().ok().map(|ref_mut| LockGuard {
            ref_mut,
            lock: self,
        })
    }

    /// Get a mutable reference to the locked value.
    pub fn get_mut(&mut self) -> &mut T {
        self.inner.get_mut()
    }
}

impl<T> Clone for Lock<T>
where
    T: Clone,
{
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            wakers: WakerSet::new(),
        }
    }
}

impl<T> Default for Lock<T>
where
    T: Default,
{
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T> From<T> for Lock<T> {
    fn from(value: T) -> Self {
        Lock::new(value)
    }
}

/// Future aquiring a lock.
#[derive(Debug)]
pub struct Aquire<'t, T> {
    /// Lock that is to be aquired.
    lock: &'t Lock<T>,
    /// Id of this aquire.
    id: WakerId,
}

impl<'t, T> Future for Aquire<'t, T> {
    type Output = LockGuard<'t, T>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match self.lock.inner.try_borrow_mut() {
            Ok(ref_mut) => Poll::Ready(LockGuard {
                ref_mut,
                lock: self.lock,
            }),
            Err(_) => {
                self.lock.wakers.update(&self.id, cx.waker());
                Poll::Pending
            }
        }
    }
}

impl<'t, T> Drop for Aquire<'t, T> {
    fn drop(&mut self) {
        self.lock.wakers.remove(&self.id);
    }
}

/// Lock guard.
#[derive(Debug)]
pub struct LockGuard<'t, T> {
    /// Reference to guarded value.
    ref_mut: RefMut<'t, T>,
    /// Reference to lock.
    lock: &'t Lock<T>,
}

impl<T> DerefMut for LockGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.ref_mut
    }
}

impl<T> Deref for LockGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &Self::Target {
        &self.ref_mut
    }
}

impl<T> Drop for LockGuard<'_, T> {
    fn drop(&mut self) {
        self.lock.wakers.wake_all();
    }
}
