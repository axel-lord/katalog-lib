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

#[cfg(feature = "serde")]
impl<T> ::serde::Serialize for Timeout<T>
where
    T: ::serde::Serialize,
{
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: ::serde::Serializer,
    {
        match self {
            Timeout::Timeout => serializer.serialize_unit_variant("Timeout", 0, "Timeout"),
            Timeout::Value(value) => {
                serializer.serialize_newtype_variant("Timeout", 1, "Value", value)
            }
        }
    }
}

#[cfg(feature = "serde")]
impl<'de, T> ::serde::Deserialize<'de> for Timeout<T>
where
    T: ::serde::Deserialize<'de>,
{
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: ::serde::Deserializer<'de>,
    {
        use ::core::marker::PhantomData;

        const VARIANTS: &[&str] = &["Timeout", "Value"];
        enum Discr {
            Timeout,
            Value,
        }

        struct DiscrVisitor;
        impl<'de> ::serde::de::Visitor<'de> for DiscrVisitor {
            type Value = Discr;
            fn expecting(&self, formatter: &mut ::core::fmt::Formatter) -> ::core::fmt::Result {
                formatter.write_str("variant identifier")
            }

            fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E>
            where
                E: ::serde::de::Error,
            {
                match v {
                    0 => Ok(Discr::Timeout),
                    1 => Ok(Discr::Value),
                    _ => Err(::serde::de::Error::invalid_value(
                        ::serde::de::Unexpected::Unsigned(v),
                        &"variant index 0 <= i < 2",
                    )),
                }
            }

            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                match v {
                    "Timeout" => Ok(Discr::Timeout),
                    "Value" => Ok(Discr::Value),
                    _ => Err(::serde::de::Error::unknown_variant(v, VARIANTS)),
                }
            }

            fn visit_bytes<E>(self, v: &[u8]) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                match v {
                    b"Timeout" => Ok(Discr::Timeout),
                    b"Value" => Ok(Discr::Value),
                    _ => Err(::serde::de::Error::unknown_variant(
                        &String::from_utf8_lossy(v),
                        VARIANTS,
                    )),
                }
            }
        }

        impl<'de> ::serde::Deserialize<'de> for Discr {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: ::serde::Deserializer<'de>,
            {
                deserializer.deserialize_identifier(DiscrVisitor)
            }
        }

        struct Visitor<'de, T> {
            _p: PhantomData<(Timeout<T>, &'de ())>,
        }

        impl<'de, T> ::serde::de::Visitor<'de> for Visitor<'de, T>
        where
            T: ::serde::Deserialize<'de>,
        {
            type Value = Timeout<T>;
            fn expecting(&self, formatter: &mut ::core::fmt::Formatter) -> ::core::fmt::Result {
                formatter.write_str("enum Timeout")
            }

            fn visit_enum<A>(self, data: A) -> Result<Self::Value, A::Error>
            where
                A: ::serde::de::EnumAccess<'de>,
            {
                match data.variant()? {
                    (Discr::Timeout, v) => {
                        ::serde::de::VariantAccess::unit_variant(v)?;
                        Ok(Timeout::Timeout)
                    }
                    (Discr::Value, v) => {
                        let v = ::serde::de::VariantAccess::newtype_variant(v)?;
                        Ok(Timeout::Value(v))
                    }
                }
            }
        }

        deserializer.deserialize_enum("Timeout", VARIANTS, Visitor { _p: PhantomData })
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
