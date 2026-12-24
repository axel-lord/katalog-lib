//! Non send/sync read-write lock for use in async code.

use ::core::{
    cell::{Cell, Ref, RefCell, RefMut},
    ops::{Deref, DerefMut},
    pin::Pin,
    task::{Context, Poll},
};

use crate::{WakerId, WakerSet};

/// A non-parallell read-write lock.
#[derive(Debug)]
pub struct RwLock<T> {
    /// Wrapped refcell.
    inner: RefCell<T>,
    /// How many futures are waiting for write access.
    waiting: Cell<u64>,
    /// Wakers fo futures waiting for write or read access.
    wakers: WakerSet,
}

impl<T> RwLock<T> {
    /// Construct a new read-write lock.
    pub const fn new(value: T) -> Self {
        Self {
            inner: RefCell::new(value),
            waiting: Cell::new(0),
            wakers: WakerSet::new(),
        }
    }

    /// Attempt to aquire a [ReadGuard].
    ///
    /// [None] is returned if either there existsa [WriteGuard] for the lock,
    /// or if any futures are waiting for write access.
    pub fn try_read(&self) -> Option<ReadGuard<'_, T>> {
        if self.waiting.get() > 0 {
            return None;
        }
        self.inner.try_borrow().ok().map(|inner| ReadGuard {
            inner,
            wakers: self.waker_set(),
        })
    }

    /// Attempt to aquire a [WriteGuard].
    ///
    /// [None] is returned if there is another [WriteGuard] or any number of [ReadGuard].
    pub fn try_write(&self) -> Option<WriteGuard<'_, T>> {
        self.inner.try_borrow_mut().ok().map(|inner| WriteGuard {
            inner,
            wakers: self.waker_set(),
        })
    }

    /// Get a future waiting for a [ReadGuard] to be available.
    pub const fn read(&self) -> AquireRead<'_, T> {
        AquireRead {
            lock: self,
            id: WakerId::new(),
        }
    }

    /// Get a future waiting for a [WriteGuard] to be available.
    pub fn write(&self) -> AquireWrite<'_, T> {
        self.waiting.set(self.waiting.get() + 1);
        AquireWrite {
            lock: self,
            id: WakerId::new(),
        }
    }

    /// Get a mutable reference to the locked value.
    pub fn get_mut(&mut self) -> &mut T {
        self.inner.get_mut()
    }

    /// Convert into the inner value.
    pub fn into_inner(self) -> T {
        self.inner.into_inner()
    }

    /// Waker set, wakers in set are woken when an associated [ReadGuard] or [WriteGuard] is
    /// dropped.
    pub const fn waker_set(&self) -> &WakerSet {
        &self.wakers
    }
}

impl<T> Default for RwLock<T>
where
    T: Default,
{
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T> From<T> for RwLock<T> {
    fn from(value: T) -> Self {
        Self::new(value)
    }
}

/// A read guard for an [RwLock]
#[derive(Debug)]
pub struct ReadGuard<'l, T> {
    /// Wrapped [Ref]
    inner: Ref<'l, T>,
    /// Waker set of lock.
    wakers: &'l WakerSet,
}

impl<T> Deref for ReadGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl<T> Drop for ReadGuard<'_, T> {
    fn drop(&mut self) {
        self.wakers.wake_all();
    }
}

/// A write guard for an [RwLock].
#[derive(Debug)]
pub struct WriteGuard<'l, T> {
    /// Wrapped [RefMut]
    inner: RefMut<'l, T>,
    /// Waker set of lock.
    wakers: &'l WakerSet,
}

impl<T> DerefMut for WriteGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

impl<T> Deref for WriteGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl<T> Drop for WriteGuard<'_, T> {
    fn drop(&mut self) {
        self.wakers.wake_all();
    }
}

/// Future waitinh to aquire a [ReadGuard].
#[derive(Debug)]
pub struct AquireRead<'l, T> {
    /// Read-write lock.
    lock: &'l RwLock<T>,
    /// Id of waker in waker set of lock.
    id: WakerId,
}

impl<'l, T> Future for AquireRead<'l, T> {
    type Output = ReadGuard<'l, T>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if let Some(guard) = self.lock.try_read() {
            Poll::Ready(guard)
        } else {
            let Self { lock, id } = &mut *self;
            lock.waker_set().update(id, cx.waker());
            Poll::Pending
        }
    }
}

impl<T> Drop for AquireRead<'_, T> {
    fn drop(&mut self) {
        self.lock.waker_set().remove(&self.id);
    }
}

/// Future waiting to aquire a [WriteGuard]
#[derive(Debug)]
pub struct AquireWrite<'l, T> {
    /// Read-write lock.
    lock: &'l RwLock<T>,
    /// Id of waker in waker set of lock.
    id: WakerId,
}

impl<'l, T> Future for AquireWrite<'l, T> {
    type Output = WriteGuard<'l, T>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if let Some(guard) = self.lock.try_write() {
            Poll::Ready(guard)
        } else {
            let Self { lock, id } = &mut *self;
            lock.waker_set().update(id, cx.waker());
            Poll::Pending
        }
    }
}

impl<T> Drop for AquireWrite<'_, T> {
    fn drop(&mut self) {
        self.lock.waker_set().remove(&self.id);
        self.lock
            .waiting
            .set(self.lock.waiting.get().saturating_sub(1));
    }
}

#[cfg(test)]
mod tests {
    use ::core::assert_matches;

    use ::async_executor::LocalExecutor;
    use ::futures_lite::future::block_on;
    use ::pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn aquire_release() {
        block_on(async {
            let lock = RwLock::new(0);
            let guard = lock.try_write().unwrap();
            let ex = LocalExecutor::new();

            ex.spawn(async move {
                let mut guard = guard;
                *guard += 1;
            })
            .detach();

            ex.run(async {
                assert_eq!(*lock.read().await, 1);

                let w = lock.write();

                assert_matches!(lock.try_write(), Some(..));
                assert_matches!(lock.try_read(), None);
                drop(w);
                assert_matches!(lock.try_read(), Some(..));

                let r1 = lock.try_read().unwrap();
                assert_matches!(lock.try_read(), Some(..));

                let w = lock.write();
                assert_matches!(lock.try_read(), None);
                assert_matches!(lock.try_write(), None);
                drop(w);
                assert_matches!(lock.try_read(), Some(..));

                assert_eq!(*r1, 1);
            })
            .await
        })
    }
}
