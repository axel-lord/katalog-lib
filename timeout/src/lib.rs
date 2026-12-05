//! Utility to timeot futures.

use ::core::time::Duration;

use ::async_io::Timer;
use ::futures_util::{FutureExt as _, future::FusedFuture};

/// Result of a timeout ran on a future.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Timeout<T> {
    /// Timeout was reached.
    Timeout,
    /// Timeout was not reached.
    Value(T),
}

impl<T> Timeout<T> {
    /// Timeout a future, returning either the result or timeout.
    pub async fn with_future<F: FusedFuture<Output = T> + Unpin>(
        timeout: Duration,
        mut future: &mut F,
    ) -> Timeout<T> {
        let mut timeout = Timer::after(timeout).fuse();
        ::futures_util::select! {
            result = future => Timeout::Value(result),
            _ = timeout => Timeout::Timeout,
        }
    }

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
