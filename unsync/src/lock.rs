//! Non send/sync lock for async use.

use ::alloc::rc::Rc;
use ::core::{
    cell::Cell,
    fmt::Debug,
    mem::ManuallyDrop,
    ops::{Deref, DerefMut},
    pin::Pin,
    task::{Context, Poll},
};

use crate::{WakerId, WakerSet, with_cell_value};

/// A non-parallell mutex.
pub struct Lock<T> {
    /// Locked value.
    inner: Cell<Option<T>>,
    /// Wakers for waiting locks.
    wakers: WakerSet,
}

impl<T> Lock<T> {
    /// Construct a new lock guarding `value`.
    pub const fn new(value: T) -> Self {
        Self {
            inner: Cell::new(Some(value)),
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

    /// Get a [Future] waiting for the lock.
    pub fn lock_rc(self: &Rc<Self>) -> AquireRc<T> {
        AquireRc {
            lock: Rc::clone(self),
            id: WakerId::new(),
        }
    }

    /// Get a [LockGuard] if not currently locked.
    pub fn try_lock(&self) -> Option<LockGuard<'_, T>> {
        self.inner.take().map(|value| LockGuard {
            value: ManuallyDrop::new(value),
            lock: self,
        })
    }

    /// Get a [LockGuardRc] if not currently locked.
    pub fn try_lock_rc(self: &Rc<Self>) -> Option<LockGuardRc<T>> {
        self.inner.take().map(|value| LockGuardRc {
            value: ManuallyDrop::new(value),
            lock: Rc::clone(self),
        })
    }

    /// Get a mutable reference to the locked value.
    pub fn get_mut(&mut self) -> &mut T {
        self.inner.get_mut().as_mut().unwrap_or_else(|| {
            unreachable!("if self is on loan it should not be possible to get a mut reference")
        })
    }

    /// Convert into the inner value.
    pub fn into_inner(self) -> T {
        self.inner
            .into_inner()
            .unwrap_or_else(|| unreachable!("self should be on loan if no inner value exists"))
    }

    /// Waker set, wakers in set are woken when an associated [LockGuard] or [LockGuardRc] is
    /// dropped.
    pub const fn waker_set(&self) -> &WakerSet {
        &self.wakers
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

impl<T> Debug for Lock<T>
where
    T: Debug,
{
    fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
        f.debug_struct("Lock")
            .field(
                "inner",
                &::core::fmt::from_fn(|f| {
                    with_cell_value(&self.inner, |inner| Debug::fmt(inner, f))
                }),
            )
            .field("wakers", &self.wakers)
            .finish()
    }
}

/// Future aquiring a [LockGuard].
#[derive(Debug)]
pub struct Aquire<'t, T> {
    /// Lock that is to be aquired.
    lock: &'t Lock<T>,
    /// Id of this aquire.
    id: WakerId,
}

impl<'t, T> Future for Aquire<'t, T> {
    type Output = LockGuard<'t, T>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match self.lock.try_lock() {
            Some(guard) => Poll::Ready(guard),
            None => {
                self.lock.wakers.update(&mut self.id, cx.waker());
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

/// Future aquiring a [LockGuardRc].
#[derive(Debug)]
pub struct AquireRc<T> {
    /// Lock that is to be aquired.
    lock: Rc<Lock<T>>,
    /// Id of this aquire.
    id: WakerId,
}

impl<T> Future for AquireRc<T> {
    type Output = LockGuardRc<T>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match self.lock.try_lock_rc() {
            Some(guard) => Poll::Ready(guard),
            None => {
                let Self { lock, id } = &mut *self;
                lock.wakers.update(id, cx.waker());
                Poll::Pending
            }
        }
    }
}

impl<T> Drop for AquireRc<T> {
    fn drop(&mut self) {
        self.lock.wakers.remove(&self.id);
    }
}

/// Lock guard.
#[derive(Debug)]
pub struct LockGuard<'t, T> {
    /// Value on loan from the lock.
    value: ManuallyDrop<T>,
    /// Reference to lock.
    lock: &'t Lock<T>,
}

impl<T> DerefMut for LockGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.value
    }
}

impl<T> Deref for LockGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &Self::Target {
        &self.value
    }
}

impl<T> Drop for LockGuard<'_, T> {
    fn drop(&mut self) {
        let lock = self.lock;
        lock.wakers.wake_all();
        // Safety: Only place ManuallyDrop is without value is in destructor.
        let value = unsafe { ManuallyDrop::take(&mut self.value) };
        lock.inner.set(Some(value));
    }
}

/// Lock guard to a [Lock] in an [Rc].
#[derive(Debug)]
pub struct LockGuardRc<T> {
    /// Value on loan from the lock.
    value: ManuallyDrop<T>,
    /// Reference to lock.
    lock: Rc<Lock<T>>,
}

impl<T> DerefMut for LockGuardRc<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.value
    }
}

impl<T> Deref for LockGuardRc<T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        &self.value
    }
}

impl<T> Drop for LockGuardRc<T> {
    fn drop(&mut self) {
        let lock = Rc::clone(&self.lock);
        lock.wakers.wake_all();
        // Safety: Only place ManuallyDrop is without value is in destructor.
        let value = unsafe { ManuallyDrop::take(&mut self.value) };
        lock.inner.set(Some(value));
    }
}

#[cfg(test)]
mod tests {
    use ::alloc::vec::Vec;
    use ::core::assert_matches;

    use ::async_executor::LocalExecutor;
    use ::futures_lite::future::block_on;
    use ::pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn aquire_release() {
        block_on(async {
            let ex = LocalExecutor::new();
            let lock = Rc::new(Lock::new(0));

            let mut guard = lock.try_lock_rc().unwrap();

            ex.spawn(async move {
                *guard += 1;
            })
            .detach();

            assert_matches!(lock.try_lock(), None);

            ex.run(async {
                let guard = lock.lock().await;
                assert_eq!(*guard, 1);
            })
            .await;

            assert_matches!(lock.try_lock(), Some(..));
        })
    }

    #[test]
    fn concurrent_addition() {
        const N: i32 = 10;
        block_on(async {
            let ex = LocalExecutor::new();
            let lock = Rc::new(Lock::new(0));
            let mut futures = Vec::new();

            for i in 1..=N {
                let guard = lock.lock_rc();
                let task = ex.spawn(async move {
                    *guard.await += i;
                });
                futures.push(task);
            }

            ex.run(async move {
                for task in futures {
                    task.await;
                }
            })
            .await;

            assert_eq!(*lock.try_lock().unwrap(), N * (N + 1) / 2);
        })
    }
}
