//! Implementation for a double ended queue where one might wait for messages.

use ::core::{
    cell::Cell,
    fmt::Debug,
    pin::Pin,
    task::{Context, Poll},
};
use ::std::collections::vec_deque::VecDeque;

use crate::{WakerId, WakerSet, with_cell_value};

/// A double ended queue which may be used for messages.
pub struct Deque<T> {
    /// Inner deque.
    inner: Cell<VecDeque<T>>,
    /// Counter used to keep track of pops.
    wakers: WakerSet,
}

impl<T> Deque<T> {
    /// Create a new deque.
    pub const fn new() -> Self {
        Self {
            inner: Cell::new(VecDeque::new()),
            wakers: WakerSet::new(),
        }
    }

    /// Push a value to the front of the deque.
    pub fn push_front(&self, value: T) {
        with_cell_value(&self.inner, |inner| inner.push_front(value));
        self.wakers.wake_all();
    }

    /// Push a value to the back of the deque.
    pub fn push_back(&self, value: T) {
        with_cell_value(&self.inner, |inner| inner.push_back(value));
        self.wakers.wake_all();
    }

    /// Pop a value from the front of the deque when it is available.
    pub const fn pop_front(&self) -> PopFront<'_, T> {
        PopFront {
            queue: self,
            id: WakerId::new(),
        }
    }

    /// Pop a value from the back of the deque when it is available.
    pub const fn pop_back(&self) -> PopBack<'_, T> {
        PopBack {
            queue: self,
            id: WakerId::new(),
        }
    }

    /// Try to pop a value from the front of the queue.
    pub fn try_pop_front(&self) -> Option<T> {
        with_cell_value(&self.inner, |inner| inner.pop_front())
    }

    /// Try to pop a value from the back of the queue.
    pub fn try_pop_back(&self) -> Option<T> {
        with_cell_value(&self.inner, |inner| inner.pop_back())
    }

    /// Waker set, wakers in set are woken when an item is pushed to the queue
    /// or the queue is dropped.
    pub const fn waker_set(&self) -> &WakerSet {
        &self.wakers
    }
}

impl<T> Debug for Deque<T>
where
    T: Debug,
{
    fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
        with_cell_value(&self.inner, |inner| {
            f.debug_struct("Deque")
                .field("inner", &inner)
                .field("wakers", &self.wakers)
                .finish_non_exhaustive()
        })
    }
}

impl<T> Clone for Deque<T>
where
    T: Clone,
{
    fn clone(&self) -> Self {
        Self {
            inner: with_cell_value(&self.inner, |inner| Cell::new(inner.clone())),
            wakers: WakerSet::new(),
        }
    }
}

impl<T> Default for Deque<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Drop for Deque<T> {
    fn drop(&mut self) {
        self.wakers.wake_all();
    }
}

/// Future popping a value from the front of a [Deque].
#[derive(Debug)]
pub struct PopFront<'q, T> {
    /// Queue that is to be popped from.
    queue: &'q Deque<T>,
    /// Id of the waker this future registers.
    id: WakerId,
}

impl<'q, T> Future for PopFront<'q, T> {
    type Output = T;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match self.queue.try_pop_front() {
            Some(value) => Poll::Ready(value),
            None => {
                self.queue.wakers.update(&self.id, cx.waker());
                Poll::Pending
            }
        }
    }
}

impl<'q, T> Drop for PopFront<'q, T> {
    fn drop(&mut self) {
        self.queue.wakers.remove(&self.id);
    }
}

/// Future popping a value from the back of a [Deque].
#[derive(Debug)]
pub struct PopBack<'q, T> {
    /// Queue that is to be popped from.
    queue: &'q Deque<T>,
    /// Id of the waker this future registers.
    id: WakerId,
}

impl<'q, T> Future for PopBack<'q, T> {
    type Output = T;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match self.queue.try_pop_back() {
            Some(value) => Poll::Ready(value),
            None => {
                self.queue.wakers.update(&self.id, cx.waker());
                Poll::Pending
            }
        }
    }
}

impl<'q, T> Drop for PopBack<'q, T> {
    fn drop(&mut self) {
        self.queue.wakers.remove(&self.id);
    }
}

#[cfg(test)]
mod tests {
    use ::futures::executor::block_on;
    use ::pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn push_pop() {
        block_on(async {
            const N: i32 = 17;
            let deque = Deque::new();

            for i in 1..=N {
                deque.push_back(i);

                assert_eq!(deque.pop_front().await, i)
            }
        })
    }
}
