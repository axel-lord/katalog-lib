//! Non send/sync read-write lock for use in async code.

use ::core::{
    cell::{Cell, Ref, RefCell, RefMut},
    ops::{Deref, DerefMut},
};

use crate::WakerSet;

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
