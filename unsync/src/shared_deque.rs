//! Shared [Deque] with a weak counterpart able to wait for push or drop.

use ::alloc::rc::{Rc, Weak};
use ::core::{
    ops::Deref,
    pin::Pin,
    task::{Context, Poll},
};

use crate::{Deque, WakerId};

/// A shared [Deque], reference counting is used when cloning, allowing it to be
/// used for message channels.
#[derive(Debug)]
pub struct SharedDeque<T> {
    /// Shared deque.
    deque: Rc<Deque<T>>,
}

impl<T> SharedDeque<T> {
    /// Construct a shared deque from a regular deque.
    pub fn new() -> Self {
        Self::from_deque(Deque::new())
    }

    /// Get a pair of a [SharedDeque] and a [WeakDeque].
    pub fn pair() -> (Self, Self) {
        let deque = SharedDeque::new();
        (SharedDeque::clone(&deque), deque)
    }

    /// Construct a shared deque from a regular deque.
    pub fn from_deque(deque: Deque<T>) -> Self {
        Self::from_rc(Rc::new(deque))
    }

    /// Convert into the inner [Rc].
    pub fn into_rc(self) -> Rc<Deque<T>> {
        let Self { deque } = self;
        deque
    }

    /// Construct a new instance from am [Rc].
    pub const fn from_rc(deque: Rc<Deque<T>>) -> Self {
        Self { deque }
    }

    /// Downgrade to a [WeakDeque].
    pub fn downgrade(&self) -> WeakDeque<T> {
        WeakDeque::from_weak(Rc::downgrade(&self.deque))
    }

    /// Convert into a [WeakDeque].
    pub fn into_weak(self) -> WeakDeque<T> {
        self.downgrade()
    }

    /// Are there any other [SharedDeque] or [WeakDeque] instances for
    /// this [Deque].
    pub fn is_shared(&self) -> bool {
        Rc::strong_count(&self.deque) + Rc::weak_count(&self.deque) > 1
    }
}

impl<T> Clone for SharedDeque<T> {
    fn clone(&self) -> Self {
        Self {
            deque: Rc::clone(&self.deque),
        }
    }
}

impl<T> Deref for SharedDeque<T> {
    type Target = Deque<T>;

    fn deref(&self) -> &Self::Target {
        &self.deque
    }
}

impl<T> From<Rc<Deque<T>>> for SharedDeque<T> {
    fn from(value: Rc<Deque<T>>) -> Self {
        SharedDeque::from_rc(value)
    }
}

impl<T> From<SharedDeque<T>> for Rc<Deque<T>> {
    fn from(value: SharedDeque<T>) -> Self {
        value.into_rc()
    }
}

impl<T> From<Deque<T>> for SharedDeque<T> {
    fn from(value: Deque<T>) -> Self {
        SharedDeque::from_deque(value)
    }
}

impl<T> Default for SharedDeque<T> {
    fn default() -> Self {
        Self::new()
    }
}

/// A weak counterpart for [SharedDeque].
///
/// When an equivalent to [Deque::try_pop_back] or [Deque::try_pop_front] is required
/// upgrade to a [SharedDeque] then use the functions.
#[derive(Debug)]
pub struct WeakDeque<T> {
    /// Weak deque.
    deque: Weak<Deque<T>>,
}

impl<T> WeakDeque<T> {
    /// Have all the [SharedDeque] instances been dropped.
    pub fn is_disconnected(&self) -> bool {
        self.deque.strong_count() == 0
    }

    /// Convert into the inner [Weak].
    pub fn into_weak(self) -> Weak<Deque<T>> {
        let Self { deque } = self;
        deque
    }

    /// Construct a new instance from a [Weak].
    pub const fn from_weak(deque: Weak<Deque<T>>) -> Self {
        Self { deque }
    }

    /// Attempt to upgrade to a [SharedDeque].
    pub fn upgrade(&self) -> Option<SharedDeque<T>> {
        Weak::upgrade(&self.deque).map(SharedDeque::from_rc)
    }

    /// Attempt to convert into a [SharedDeque].
    pub fn try_into_shared(self) -> Option<SharedDeque<T>> {
        self.upgrade()
    }

    /// Attempt to pop a value from the front of the [Deque] when available.
    ///
    /// If the [Deque] is dropped while waiting [None] is aquired.
    pub fn pop_front(&self) -> WeakPopFront<T> {
        WeakPopFront {
            deque: WeakDeque::clone(self),
            id: WakerId::new(),
        }
    }

    /// Attempt to pop a value from the back of the [Deque] when available.
    ///
    /// If the [Deque] is dropped while waiting [None] is aquired.
    pub fn pop_back(&self) -> WeakPopBack<T> {
        WeakPopBack {
            deque: WeakDeque::clone(self),
            id: WakerId::new(),
        }
    }

    /// Attempt to push a value to the front of the [Deque].
    ///
    /// # Errors
    /// If the [Deque] has been dropped the value is returned in the [Err] variant.
    pub fn push_front(&self, value: T) -> Result<(), T> {
        let Some(deque) = self.upgrade() else {
            return Err(value);
        };
        deque.push_front(value);
        Ok(())
    }

    /// Attempt to push a value to the back of the [Deque].
    ///
    /// # Errors
    /// If the [Deque] has been dropped the value is returned in the [Err] variant.
    pub fn push_back(&self, value: T) -> Result<(), T> {
        let Some(deque) = self.upgrade() else {
            return Err(value);
        };
        deque.push_back(value);
        Ok(())
    }
}

impl<T> Clone for WeakDeque<T> {
    fn clone(&self) -> Self {
        Self {
            deque: Weak::clone(&self.deque),
        }
    }
}

impl<T> From<Weak<Deque<T>>> for WeakDeque<T> {
    fn from(value: Weak<Deque<T>>) -> Self {
        WeakDeque::from_weak(value)
    }
}

impl<T> From<WeakDeque<T>> for Weak<Deque<T>> {
    fn from(val: WeakDeque<T>) -> Self {
        val.into_weak()
    }
}

impl<T> From<SharedDeque<T>> for WeakDeque<T> {
    fn from(value: SharedDeque<T>) -> Self {
        value.into_weak()
    }
}

/// Future popping a value from the front of a [WeakDeque].
///
/// If the [Deque] is dropped [None] is awaited.
#[derive(Debug)]
pub struct WeakPopFront<T> {
    /// Deque that is to be popped from.
    deque: WeakDeque<T>,
    /// Id of the waker this future registers.
    id: WakerId,
}

impl<T> Future for WeakPopFront<T> {
    type Output = Option<T>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let Some(deque) = self.deque.upgrade() else {
            return Poll::Ready(None);
        };
        if let Some(value) = deque.try_pop_front() {
            return Poll::Ready(Some(value));
        };
        deque.waker_set().update(&mut self.id, cx.waker());
        Poll::Pending
    }
}

impl<T> Drop for WeakPopFront<T> {
    fn drop(&mut self) {
        if let Some(deque) = self.deque.upgrade() {
            deque.waker_set().remove(&self.id);
        }
    }
}

/// Future popping a value from the back of a [WeakDeque].
///
/// If the [Deque] is dropped [None] is awaited.
#[derive(Debug)]
pub struct WeakPopBack<T> {
    /// Deque that is to be popped from.
    deque: WeakDeque<T>,
    /// Id of the waker this future registers.
    id: WakerId,
}

impl<T> Future for WeakPopBack<T> {
    type Output = Option<T>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let Some(deque) = self.deque.upgrade() else {
            return Poll::Ready(None);
        };
        if let Some(value) = deque.try_pop_back() {
            return Poll::Ready(Some(value));
        };
        deque.waker_set().update(&mut self.id, cx.waker());
        Poll::Pending
    }
}

impl<T> Drop for WeakPopBack<T> {
    fn drop(&mut self) {
        if let Some(deque) = self.deque.upgrade() {
            deque.waker_set().remove(&self.id);
        }
    }
}
