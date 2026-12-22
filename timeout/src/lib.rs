//! Utility to timeot futures.

use ::core::{
    pin::Pin,
    task::{Context, Poll},
    time::Duration,
};

use ::async_io::Timer;
use ::pin_project_lite::pin_project;

/// Result of a timeout ran on a future.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[must_use]
pub enum Timeout<T> {
    /// Timeout was reached.
    Timeout,
    /// Timeout was not reached.
    Value(T),
}

impl<T> Timeout<T> {
    /// Returns the contained [`Value`][Timeout::Value] value, consuming the `self` value.
    ///
    /// # Panics
    /// Panics if the self value equals [`Timeout`][Timeout::Timeout].
    pub fn unwrap(self) -> T {
        match self {
            Timeout::Timeout => panic!("called `Timeout::unwrap()` on a `Timeout::Timeout` value"),
            Timeout::Value(value) => value,
        }
    }

    /// Returns the contained [`Value`][Timeout::Value] value, consuming the `self` value.
    ///
    /// # Panics
    /// Panics if the self value equals [`Timeout`][Timeout::Timeout] with a custom panic message `msg`.
    pub fn expect(self, msg: &str) -> T {
        match self {
            Timeout::Timeout => panic!("{msg}"),
            Timeout::Value(value) => value,
        }
    }

    /// Converts into `self` value into an [`Option`].
    ///
    /// [`Timeout`][Timeout::Timeout] is converted to [`None`], and
    /// [`Value`][Timeout::Value] is converted to [`Some`].
    pub fn value(self) -> Option<T> {
        match self {
            Timeout::Timeout => None,
            Timeout::Value(value) => Some(value),
        }
    }

    /// Returns `true` if the timeout is [`Timeout`][Timeout::Timeout].
    #[must_use]
    pub const fn is_timeout(&self) -> bool {
        matches!(self, Self::Timeout)
    }

    /// Returns `true` if the timeout is [`Value`][Timeout::Value].
    #[must_use]
    pub const fn is_value(&self) -> bool {
        matches!(self, Self::Value(..))
    }
}

impl<T> From<Timeout<T>> for Option<T> {
    fn from(value: Timeout<T>) -> Self {
        value.value()
    }
}

impl<T> From<Option<T>> for Timeout<T> {
    fn from(value: Option<T>) -> Self {
        match value {
            Some(value) => Timeout::Value(value),
            None => Timeout::Timeout,
        }
    }
}

pin_project! {
    /// A timeout applied to a future.
    ///
    /// If the timer runs out [Timeout::Timeout] is returned.
    /// Otherwise [Timeout::Value] is returned with the output of
    /// the future.
    #[derive(Debug)]
    pub struct TimeoutFuture<F> {
        #[pin]
        future: F,
        timeout: Timer,
    }
}

impl<F> TimeoutFuture<F>
where
    F: Future,
{
    /// Create a new timeout for the given future with the given timeout.
    pub fn new(future: F, duration: Duration) -> Self {
        Self {
            future,
            timeout: Timer::after(duration),
        }
    }
}

impl<F> Future for TimeoutFuture<F>
where
    F: Future,
{
    type Output = Timeout<F::Output>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut this = self.project();

        if let Poll::Ready(value) = this.future.poll(cx) {
            return Poll::Ready(Timeout::Value(value));
        }

        if Pin::new(&mut this.timeout).poll(cx).is_ready() {
            return Poll::Ready(Timeout::Timeout);
        }

        Poll::Pending
    }
}

/// Extension trait for [Future]. Adding a timeout function.
pub trait TimeoutExt: Future {
    /// Apply a timeout of `duration` to this future.
    fn timeout(self, duration: Duration) -> TimeoutFuture<Self>
    where
        Self: Sized,
    {
        TimeoutFuture::new(self, duration)
    }

    /// Timeout a mutable reference of this future.
    fn timeout_mut(&mut self, duration: Duration) -> TimeoutFuture<&mut Self>
    where
        Self: Unpin,
    {
        TimeoutFuture::new(self, duration)
    }
}

impl<F> TimeoutExt for F where F: Future {}
