//! Message channel.

use ::core::{
    ops::ControlFlow::{self, Break, Continue},
    time::Duration,
};
use ::std::{
    io::{self, ErrorKind},
    time::Instant,
};

use ::async_net::unix::UnixStream;
use ::bytes::{Bytes, BytesMut};
use ::futures_lite::io::{AsyncReadExt, AsyncWriteExt};
use ::katalog_lib_timeout::{Timeout, TimeoutExt};
use ::katalog_lib_unsync::{SharedDeque, WeakDeque};

use crate::util::MessageSize;

/// Reason reading/writing from/to a stream stopped, not
/// including errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Stop {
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
    write_timeout: Duration,
    write_interrupt: Duration,
    break_condition: Option<&dyn Fn() -> bool>,
) -> ControlFlow<Result<Stop, io::Error>> {
    let start = Instant::now();
    if buf.is_empty() {
        return Continue(());
    }
    let mut write_all = stream.write_all(buf);
    loop {
        match write_all.timeout_mut(write_interrupt).await {
            Timeout::Timeout => {
                if let Some(break_condition) = break_condition
                    && break_condition()
                {
                    return Break(Ok(Stop::Break));
                }
                if Instant::now() - start > write_timeout {
                    return Break(Err(io::Error::other("stream considered abandoned")));
                }
            }
            Timeout::Value(result) => match result {
                Ok(_) => return Continue(()),
                Err(err) => match err.kind() {
                    ErrorKind::BrokenPipe | ErrorKind::UnexpectedEof => {
                        return Break(Ok(Stop::Eof));
                    }
                    _ => return Break(Err(err)),
                },
            },
        }
    }
}

/// Write a message with size 0 to writer
async fn ping(
    stream: &mut UnixStream,
    write_timeout: Duration,
    write_interrupt: Duration,
    break_condition: Option<&dyn Fn() -> bool>,
) -> ControlFlow<Result<Stop, io::Error>> {
    write_to_stream(stream, &[], write_timeout, write_interrupt, break_condition).await
}

/// Read a fixed size message from stream.
async fn read_from_stream(
    stream: &mut UnixStream,
    buf: &mut [u8],
    read_timeout: Duration,
    read_interrupt: Duration,
    break_condition: Option<&dyn Fn() -> bool>,
) -> ControlFlow<Result<Stop, io::Error>> {
    let start = Instant::now();
    if buf.is_empty() {
        return Continue(());
    }
    let mut read_exact = stream.read_exact(buf);
    loop {
        match read_exact.timeout_mut(read_interrupt).await {
            Timeout::Timeout => {
                if let Some(break_condition) = break_condition
                    && break_condition()
                {
                    return Break(Ok(Stop::Break));
                }
                if Instant::now() - start > read_timeout {
                    return Break(Err(io::Error::other("stream considered abandoned")));
                }
            }
            Timeout::Value(result) => match result {
                Ok(_) => return Continue(()),
                Err(err) => match err.kind() {
                    ErrorKind::BrokenPipe | ErrorKind::UnexpectedEof => {
                        return Break(Ok(Stop::Eof));
                    }
                    _ => return Break(Err(err)),
                },
            },
        }
    }
}

/// Configuration of a channel.
#[derive(Debug, Clone)]
pub struct ChannelConfig {
    /// Timeout between interrupts when reading from stream.
    read_interrupt: Duration,
    /// Timeout between interrupts when writing to stream.
    write_interrupt: Duration,
    /// Timeout between interrupts when receiving outgoing messages.
    receive_interrupt: Duration,
    /// Timeout when writing to stream after which the stream is considered abandoned.
    write_timeout: Duration,
    /// Timeout when reading from a stream after which the stream is considered abandoned.
    /// Write end should ping the stream at a lower rate (write_interrupt) to avoid this
    /// when nothing is sent.
    read_timeout: Duration,
    /// Max received message size.
    max_received_size: MessageSize,
    /// Max sent message size.
    max_sent_size: MessageSize,
}

impl ChannelConfig {
    /// Create a new config with default values.
    pub const fn new() -> Self {
        Self {
            read_interrupt: Duration::from_millis(200),
            write_interrupt: Duration::from_millis(200),
            receive_interrupt: Duration::from_millis(200),
            write_timeout: Duration::from_secs(5),
            read_timeout: Duration::from_secs(5),
            max_received_size: 4_294_967_295,
            max_sent_size: 4_294_967_295,
        }
    }
}

impl Default for ChannelConfig {
    fn default() -> Self {
        Self::new()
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
    config: &ChannelConfig,
) -> Result<Stop, io::Error> {
    let break_condition: &dyn Fn() -> bool = &|| sender.is_disconnected();
    let break_condition = Some(break_condition);

    let mut buf = [0u8; size_of::<MessageSize>()];
    loop {
        if let Break(result) = read_from_stream(
            &mut stream,
            &mut buf,
            config.read_timeout,
            config.read_interrupt,
            break_condition,
        )
        .await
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

        if let Break(result) = read_from_stream(
            &mut stream,
            &mut buf,
            config.read_timeout,
            config.read_interrupt,
            break_condition,
        )
        .await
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
    config: &ChannelConfig,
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
                    if let Break(result) = ping(
                        &mut stream,
                        config.write_timeout,
                        config.write_interrupt,
                        break_condition,
                    )
                    .await
                    {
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
                if let Break(result) = write_to_stream(
                    &mut stream,
                    &buf,
                    config.write_timeout,
                    config.write_interrupt,
                    break_condition,
                )
                .await
                {
                    return result;
                }

                // No need to write message if zero-sized.
                if message_size == 0 {
                    continue;
                }

                if let Break(result) = write_to_stream(
                    &mut stream,
                    &message,
                    config.write_timeout,
                    config.write_interrupt,
                    break_condition,
                )
                .await
                {
                    return result;
                }
            }
            Outgoing::Kill => {
                let message = &MessageSize::MAX.to_le_bytes();
                if let Break(result) = write_to_stream(
                    &mut stream,
                    message,
                    config.write_timeout,
                    config.write_interrupt,
                    break_condition,
                )
                .await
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
pub struct Handle {
    /// Message sender.
    tx: SharedDeque<Outgoing>,
    /// Message receiver.
    rx: SharedDeque<Incoming>,
}

impl Handle {
    /// Send a kill message to the outgoing channel and drop all handles.
    pub fn kill(self) {
        let Self { tx, rx } = self;
        drop(rx);
        tx.push_back(Outgoing::Kill);
    }

    /// Send a message through the outgoing sender of the channel.
    pub fn send(&self, message: Bytes) {
        self.send_raw(Outgoing::Message(message));
    }

    /// Send a raw message through the outgoing sender.
    pub(crate) fn send_raw(&self, message: Outgoing) {
        self.tx.push_back(message);
    }

    /// Get an outging sender for this handle.
    pub fn sender(&self) -> OutgoingSender {
        OutgoingSender {
            weak: self.tx.downgrade(),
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

/// Result of joining ipc channel.
#[derive(Debug)]
pub struct ChannelResult {
    /// Result for reader end.
    pub read_incoming: Result<Stop, io::Error>,
    /// Result for writer end.
    pub write_outgoing: Result<Stop, io::Error>,
}

/// Create a channel with unbounded intra-process senders and receivers.
pub(crate) fn unbounded(
    stream: UnixStream,
) -> (
    impl Future<Output = ChannelResult>,
    Handle,
    OutgoingSender,
    IncomingReceiver,
) {
    let (tx, outgoing_receiver) = SharedDeque::pair();
    let (incoming_sender, rx) = SharedDeque::pair();
    let incoming = IncomingReceiver {
        weak: rx.downgrade(),
    };
    let outgoing = OutgoingSender {
        weak: tx.downgrade(),
    };
    let handle = Handle { tx, rx };

    (
        async move {
            let config = ChannelConfig::new();
            let receiver_stream = stream.clone();
            let writer_stream = stream;
            let recv = receive_incoming(incoming_sender.into_weak(), receiver_stream, &config);
            let send = send_outgoing(outgoing_receiver.into_weak(), writer_stream, &config);
            let (read_incoming, write_outgoing) = ::futures_lite::future::zip(recv, send).await;
            ChannelResult {
                read_incoming,
                write_outgoing,
            }
        },
        handle,
        outgoing,
        incoming,
    )
}

#[cfg(test)]
mod tests {
    use ::core::time::Duration;

    use ::pretty_assertions::*;

    use super::*;

    /// Initialize the loger.
    fn init_log() {
        _ = ::env_logger::builder()
            .filter_level(::log::LevelFilter::Info)
            .is_test(true)
            .try_init();
    }

    #[test]
    fn simple_sync_test() {
        init_log();
        let (stream_a, stream_b) = UnixStream::pair().unwrap();

        let (channel_a, h_a, outgoing, _) = unbounded(stream_a);
        let (channel_b, h_b, _, incoming) = unbounded(stream_b);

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

            task_a.timeout_mut(Duration::from_secs(5)).await.unwrap();
            task_b.timeout_mut(Duration::from_secs(5)).await.unwrap();
        }));
    }
}
