//! Message channel.

use ::core::ops::ControlFlow::{self, Break, Continue};
use ::std::{
    io::{self, ErrorKind},
    rc::Rc,
};

use ::async_net::unix::UnixStream;
use ::bytes::{Bytes, BytesMut};
use ::futures_lite::io::{AsyncReadExt, AsyncWriteExt};
use ::katalog_lib_timeout::{Timeout, TimeoutExt};
use ::katalog_lib_unsync::{SharedDeque, WeakDeque};
use ::log::trace;

use crate::{Config, util::MessageSize};

/// Reason reading/writing from/to a stream stopped, not
/// including errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Stop {
    /// The stream reading/writing stopped due to a break condition.
    /// Likely missing channel receivers/transmitters.
    Break,
    /// The end of the stream was reached. Eof or broken pipe.
    /// An expected way for the channel to close.
    Eof,
}

/// Write a fixed size message to stream.
///
/// A break return value indicates nothing more may be written
/// to stream and may contain an error as a reason.
async fn write_to_stream(
    stream: &mut UnixStream,
    buf: &[u8],
    config: &Config,
    break_condition: Option<&dyn Fn() -> bool>,
) -> ControlFlow<Result<Stop, io::Error>> {
    if buf.is_empty() {
        return Continue(());
    }
    let write_interrupt = config.write_interrupt;
    let write_buf = async move {
        let mut write_all = stream.write_all(buf);
        loop {
            match write_all.timeout_mut(write_interrupt).await {
                Timeout::Value(Ok(())) => {
                    break Continue(());
                }
                Timeout::Value(Err(err)) => match err.kind() {
                    ErrorKind::BrokenPipe | ErrorKind::UnexpectedEof => {
                        break Break(Ok(Stop::Eof));
                    }
                    _ => break Break(Err(err)),
                },
                Timeout::Timeout => {
                    if let Some(break_condition) = break_condition
                        && break_condition()
                    {
                        break Break(Ok(Stop::Eof));
                    }
                }
            };
        }
    };

    match write_buf.timeout(config.write_timeout).await {
        Timeout::Value(result) => result,
        Timeout::Timeout => Break(Err(io::Error::other("stream considered abandoned"))),
    }
}

/// Write a message with size 0 to writer
async fn ping(
    stream: &mut UnixStream,
    config: &Config,
    break_condition: Option<&dyn Fn() -> bool>,
) -> ControlFlow<Result<Stop, io::Error>> {
    let null: MessageSize = 0;
    let result = write_to_stream(stream, &null.to_be_bytes(), config, break_condition).await;
    trace!("sent ping {result:?}");
    result
}

/// Read a fixed size message from stream.
async fn read_from_stream(
    stream: &mut UnixStream,
    buf: &mut [u8],
    config: &Config,
    break_condition: Option<&dyn Fn() -> bool>,
) -> ControlFlow<Result<Stop, io::Error>> {
    if buf.is_empty() {
        return Continue(());
    }
    let read_interrupt = config.read_interrupt;
    let read_to_buf = async move {
        let mut read_exact = stream.read_exact(buf);
        loop {
            match read_exact.timeout_mut(read_interrupt).await {
                Timeout::Value(Ok(())) => {
                    break Continue(());
                }
                Timeout::Value(Err(err)) => match err.kind() {
                    ErrorKind::BrokenPipe | ErrorKind::UnexpectedEof => {
                        break Break(Ok(Stop::Eof));
                    }
                    _ => break Break(Err(err)),
                },
                Timeout::Timeout => {
                    if let Some(break_condition) = break_condition
                        && break_condition()
                    {
                        break Break(Ok(Stop::Eof));
                    }
                }
            }
        }
    };

    match read_to_buf.timeout(config.read_timeout).await {
        Timeout::Value(result) => result,
        Timeout::Timeout => Break(Err(io::Error::other("stream considered abandoned"))),
    }
}

/// Incoming message.
#[derive(Debug, Clone)]
struct Incoming(Bytes);

/// Receive incoming messages forwarding them through `sender`.
///
/// # Errors
/// If the received message is too large, or an io error occurs on the stream.
async fn receive_incoming(
    sender: WeakDeque<Incoming>,
    mut stream: UnixStream,
    config: Rc<Config>,
) -> Result<Stop, io::Error> {
    let break_condition: &dyn Fn() -> bool = &|| sender.is_disconnected();
    let break_condition = Some(break_condition);

    let mut buf = [0u8; size_of::<MessageSize>()];
    loop {
        if let Break(result) =
            read_from_stream(&mut stream, &mut buf, &config, break_condition).await
        {
            return result;
        }

        let message_size = MessageSize::from_le_bytes(buf);

        // Stop message magic number.
        if message_size == MessageSize::MAX {
            return Ok(Stop::Break);
        }

        // Reject large messages.
        if message_size > config.max_received_size {
            return Err(io::Error::other("message size too large"));
        }

        // Do not bother reading further if pinged.
        if message_size == 0 {
            continue;
        }

        let message_size = message_size.try_into().map_err(io::Error::other)?;
        let mut buf = BytesMut::zeroed(message_size);

        if let Break(result) =
            read_from_stream(&mut stream, &mut buf, &config, break_condition).await
        {
            return result;
        }

        if sender.push_back(Incoming(buf.into())).is_err() {
            return Ok(Stop::Break);
        }
    }
}

/// Outgoing message.
#[derive(Debug, Clone)]
pub(crate) enum Outgoing {
    /// Send bytes as a message.
    Message(Bytes),
    /// Kill the channel.
    Kill,
}

/// Push outgoing messages to stream receiving them from `receiver`.
///
/// # Errors
/// If the message to send is too large, or an io error occurs on the stream.
async fn send_outgoing(
    receiver: WeakDeque<Outgoing>,
    mut stream: UnixStream,
    config: Rc<Config>,
) -> Result<Stop, io::Error> {
    let break_condition: &dyn Fn() -> bool = &|| receiver.is_disconnected();
    let break_condition = Some(break_condition);

    loop {
        let mut recv = receiver.pop_front();
        let message = loop {
            match recv.timeout_mut(config.receive_interrupt).await {
                Timeout::Timeout => {
                    if receiver.is_disconnected() {
                        return Ok(Stop::Break);
                    }
                    if let Break(result) = ping(&mut stream, &config, break_condition).await {
                        trace!("ping results in return");
                        return result;
                    }
                }
                Timeout::Value(result) => match result {
                    Some(message) => break message,
                    None => return Ok(Stop::Break),
                },
            }
        };

        match message {
            Outgoing::Message(message) => {
                let message_size: MessageSize =
                    message.len().try_into().map_err(io::Error::other)?;

                // Reject large messages.
                if message_size > config.max_sent_size {
                    return Err(io::Error::other("message size too large"));
                }

                let buf = message_size.to_le_bytes();
                if let Break(result) =
                    write_to_stream(&mut stream, &buf, &config, break_condition).await
                {
                    return result;
                }

                // No need to write message if zero-sized.
                if message_size == 0 {
                    continue;
                }

                if let Break(result) =
                    write_to_stream(&mut stream, &message, &config, break_condition).await
                {
                    return result;
                }
            }
            Outgoing::Kill => {
                let message = &MessageSize::MAX.to_le_bytes();
                if let Break(result) =
                    write_to_stream(&mut stream, message, &config, break_condition).await
                {
                    return result;
                }
                // Exit after sending kill command.
                return Ok(Stop::Break);
            }
        }
    }
}

/// Sender used to send outgoing messages.
#[derive(Debug, Clone)]
pub(crate) struct Handle {
    /// Message sender.
    tx: SharedDeque<Outgoing>,
    /// Message receiver.
    rx: SharedDeque<Incoming>,
}

impl Handle {
    /// Get an outging sender for this handle.
    pub fn outgoing(&self) -> OutgoingSender {
        OutgoingSender {
            weak: self.tx.downgrade(),
        }
    }

    /// Get an outgoing receiver for this handle.
    pub fn incoming(&self) -> IncomingReceiver {
        IncomingReceiver {
            weak: self.rx.downgrade(),
        }
    }
}

/// Weak outgoing sender which does not contribute
/// to reference count but has to be upgraded to use.
#[derive(Debug, Clone)]
pub struct OutgoingSender {
    /// Wrapped weak sender.
    weak: WeakDeque<Outgoing>,
}

impl OutgoingSender {
    /// Get a pair of a sender and the backing shared deque.
    pub(crate) fn new() -> (OutgoingSender, SharedDeque<Outgoing>) {
        let (tx, rx) = SharedDeque::pair();
        (
            OutgoingSender {
                weak: tx.into_weak(),
            },
            rx,
        )
    }

    /// Send a raw message.
    pub(crate) fn send_raw(&self, message: Outgoing) -> Result<(), Outgoing> {
        self.weak.push_back(message)
    }

    /// Send a message.
    ///
    /// # Errors
    /// If there are no receivers the message is returned.
    pub fn send(&self, message: Bytes) -> Result<(), Bytes> {
        match self.send_raw(Outgoing::Message(message)) {
            Ok(_) => Ok(()),
            Err(Outgoing::Message(message)) => Err(message),
            Err(..) => unreachable!(),
        }
    }

    /// Send a kill message to the channel.
    ///
    /// If the channel is already closed `false` is returned.
    pub fn kill_channel(&self) -> bool {
        self.weak.push_back(Outgoing::Kill).is_ok()
    }
}

/// Weak incoming receiver which does not contribute to reference count
/// but has to be upgraded to use.
#[derive(Debug, Clone)]
pub(crate) struct IncomingReceiver {
    /// Wrapped weak receiver.
    weak: WeakDeque<Incoming>,
}

impl IncomingReceiver {
    /// Receive a message. None if channel is closed.
    pub async fn recv(&self) -> Option<Bytes> {
        let Incoming(message) = self.weak.pop_front().await?;
        Some(message)
    }
}

/// A Created channel.
#[derive(Debug)]
pub(crate) struct Channel<FR, FW> {
    /// Future reading incoming messages.
    pub read_incoming: FR,
    /// Future writing outgoing messages.
    pub write_outgoing: FW,
    /// Handle for the read and write queues.
    pub handle: Handle,
}

impl<FR, FW> Channel<FR, FW> {}
/// Create a new channel.
pub fn new_channel(
    stream: UnixStream,
    config: Rc<Config>,
) -> Channel<impl Future<Output = io::Result<Stop>>, impl Future<Output = io::Result<Stop>>> {
    let (tx, outgoing_receiver) = SharedDeque::pair();
    let (incoming_sender, rx) = SharedDeque::pair();
    let handle = Handle { tx, rx };

    let receiver_stream = stream;
    let writer_stream = receiver_stream.clone();

    let incoming_sender = incoming_sender.into_weak();
    let outgoing_receiver = outgoing_receiver.into_weak();

    let read_config = Rc::clone(&config);
    let read_incoming = async move {
        let result = receive_incoming(incoming_sender, receiver_stream, read_config).await;
        trace!("receive_incoming finished");
        result
    };
    let write_outgoing = async move {
        let result = send_outgoing(outgoing_receiver, writer_stream, config).await;
        trace!("send_outgoing finished");
        result
    };

    Channel {
        read_incoming,
        write_outgoing,
        handle,
    }
}

#[cfg(test)]
mod tests {
    use ::core::time::Duration;

    use ::futures_lite::future::Zip;
    use ::katalog_lib_test_help::init_log;
    use ::pretty_assertions::*;

    use super::*;

    /// Split channel into a future driving both reads and writes, and the handle.
    ///
    /// The output of the future is a tuple of the read and write result.
    pub fn into_future<FR, FW>(this: Channel<FR, FW>) -> (Zip<FR, FW>, Handle)
    where
        FR: Future,
        FW: Future,
    {
        let Channel {
            read_incoming,
            write_outgoing,
            handle,
        } = this;
        let future = ::futures_lite::future::zip(read_incoming, write_outgoing);
        (future, handle)
    }

    #[test]
    fn simple_sync_test() {
        init_log();
        let config = Rc::new(Config::new());
        let (stream_a, stream_b) = UnixStream::pair().unwrap();

        let (channel_a, h_a) = into_future(new_channel(stream_a, config.clone()));
        let (channel_b, h_b) = into_future(new_channel(stream_b, config.clone()));
        let outgoing = h_a.outgoing();
        let incoming = h_b.incoming();

        let executor = ::async_executor::LocalExecutor::new();

        ::async_io::block_on(executor.run(async {
            let mut task_a = executor.spawn(channel_a);
            let mut task_b = executor.spawn(channel_b);

            outgoing.send("Hello there!".as_bytes().into()).unwrap();

            let message = incoming.recv().await;
            let message = String::from_utf8(message.unwrap().into()).unwrap();

            assert_str_eq!(message, "Hello there!");

            outgoing.send("Hello there2!".as_bytes().into()).unwrap();

            let message = incoming.recv().await;
            let message = String::from_utf8(message.unwrap().into()).unwrap();

            assert_str_eq!(message, "Hello there2!");
            drop((h_a, h_b));
            ::log::info!("waiting for stop");

            let (a_r, a_w) = task_a.timeout_mut(Duration::from_secs(5)).await.unwrap();
            a_r.unwrap();
            a_w.unwrap();
            let (b_r, b_w) = task_b.timeout_mut(Duration::from_secs(5)).await.unwrap();
            b_r.unwrap();
            b_w.unwrap();
        }));
    }
}
