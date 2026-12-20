//! Implementation of a channel which sends a single message.

use ::alloc::rc::{Rc, Weak};
use ::core::{
    cell::Cell,
    fmt::Debug,
    pin::Pin,
    task::{Context, Poll, Waker},
};

use crate::with_cell_value;

/// Internal state of the channel, stored in an [Rc]
struct LocalOneshotChannel<T> {
    /// Message sent on channel
    message: Cell<Option<T>>,
    /// Waker to be woken when message has been sent.
    waker: Cell<Option<Waker>>,
}

impl<T> Debug for LocalOneshotChannel<T>
where
    T: Debug,
{
    fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
        f.debug_struct("OnshotState")
            .field(
                "message",
                &::core::fmt::from_fn(|f| {
                    with_cell_value(&self.message, |message| {
                        <Option<T> as Debug>::fmt(message, f)
                    })
                }),
            )
            .finish_non_exhaustive()
    }
}

/// A sender for sending a message on a oneshot channel.
#[derive(Debug)]
pub struct LocalOneshotSender<T> {
    /// State shared between sender and receiver.
    channel: Weak<LocalOneshotChannel<T>>,
}

impl<T> LocalOneshotSender<T> {
    /// Send a value on the channel.
    ///
    ///
    /// # Errors
    /// if there is no receiver end at time of sending
    /// the message is returned in the [Err] variant.
    ///
    /// The receiver may still be dropped before receiving
    /// the message if [Ok] is returned.
    pub fn send(self, value: T) -> Result<(), T> {
        if let Some(channel) = Weak::upgrade(&self.channel) {
            channel.message.set(Some(value));
            if let Some(waker) = channel.waker.take() {
                waker.wake();
            }
            Ok(())
        } else {
            Err(value)
        }
    }
}

impl<T> Drop for LocalOneshotSender<T> {
    fn drop(&mut self) {
        if let Some(channel) = Weak::upgrade(&self.channel)
            && let Some(waker) = channel.waker.take()
        {
            waker.wake();
        }
    }
}

/// A future returning a message sent on a oneshot channel.
///
/// If the result is [None] the sender was dropped before sending
/// a message.
#[derive(Debug)]
pub struct LocalOneshotReceiver<T> {
    /// State shared between sender and receiver.
    channel: Rc<LocalOneshotChannel<T>>,
}

impl<T> Future for LocalOneshotReceiver<T> {
    type Output = Option<T>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if let Some(message) = self.channel.message.take() {
            Poll::Ready(Some(message))
        } else {
            // If there are no weak Rcs no message will ever be sent on this
            // channel.
            if Rc::weak_count(&self.channel) == 0 {
                return Poll::Ready(None);
            }

            // Replace the channel waker.
            if let Some(mut waker) = self.channel.waker.take() {
                waker.clone_from(cx.waker());
                self.channel.waker.set(Some(waker));
            } else {
                self.channel.waker.set(Some(cx.waker().clone()));
            };
            Poll::Pending
        }
    }
}

/// Construct a local oneshot channel
pub fn local_oneshot_channel<T>() -> (LocalOneshotSender<T>, LocalOneshotReceiver<T>) {
    let channel = Rc::new(LocalOneshotChannel {
        message: Cell::new(None),
        waker: Cell::new(None),
    });
    (
        LocalOneshotSender {
            channel: Rc::downgrade(&channel),
        },
        LocalOneshotReceiver { channel },
    )
}

#[cfg(test)]
mod tests {
    use ::async_executor::LocalExecutor;
    use ::futures_lite::future::block_on;
    use ::pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn single_message() {
        block_on(async {
            let (tx, rx) = local_oneshot_channel();
            assert_eq!(tx.send(u64::MAX), Ok(()));
            assert_eq!(rx.await, Some(u64::MAX));
        })
    }

    // A more complex situation with two channels of which
    // one is in a task.
    #[test]
    fn return_message() {
        block_on(async {
            let ex = LocalExecutor::new();
            let (tx1, rx1) = local_oneshot_channel();
            let (tx2, rx2) = local_oneshot_channel();

            ex.spawn(async move {
                tx2.send(rx1.await.unwrap()).unwrap();
            })
            .detach();

            ex.run(async move {
                tx1.send(u32::MAX).unwrap();
                assert_eq!(rx2.await, Some(u32::MAX));
            })
            .await
        })
    }

    // Receiver detects if the sender was dropped before
    // sending message.
    #[test]
    fn dropped_sender() {
        block_on(async {
            let (tx, rx) = local_oneshot_channel::<i32>();
            drop(tx);
            assert_eq!(rx.await, None)
        })
    }

    // Sender detects if the receiver was dropped
    // before the message was sent.
    #[test]
    fn dropped_receiver() {
        let (tx, rx) = local_oneshot_channel();
        drop(rx);
        assert_eq!(tx.send(i32::MIN), Err(i32::MIN));
    }

    // Sender cannot react to the receiver being dropped after
    // message is sent.
    #[test]
    fn dropped_receiver_late() {
        let (tx, _rx) = local_oneshot_channel();
        assert_eq!(tx.send(u8::MAX), Ok(()));
    }
}
