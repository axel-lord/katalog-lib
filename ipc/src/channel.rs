//! Sync impl.

use ::core::{
    ops::ControlFlow::{self, Break, Continue},
    time::Duration,
};
use ::std::{
    io::{self, ErrorKind},
    time::Instant,
};

use ::bytes::{Bytes, BytesMut};
use ::flume::{RecvTimeoutError, SendTimeoutError};
use ::futures_util::FutureExt as _;
use ::katalog_lib_timeout::Timeout;
use ::smol::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::unix::UnixStream,
};

use crate::util::MessageSize;

/// Reason reading/writing from/to a stream stopped, not
/// including errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StopReason {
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
    break_condition: Option<&(dyn Sync + Fn() -> bool)>,
) -> ControlFlow<Result<StopReason, io::Error>> {
    let start = Instant::now();
    if buf.is_empty() {
        return Continue(());
    }
    let mut write_all = stream.write_all(buf).fuse();
    loop {
        match Timeout::with_future(write_interrupt, &mut write_all).await {
            Timeout::Timeout => {
                if let Some(break_condition) = break_condition
                    && break_condition()
                {
                    return Break(Ok(StopReason::Break));
                }
                if Instant::now() - start > write_timeout {
                    return Break(Err(io::Error::other("stream considered abandoned")));
                }
            }
            Timeout::Value(result) => match result {
                Ok(_) => return Continue(()),
                Err(err) => match err.kind() {
                    ErrorKind::BrokenPipe | ErrorKind::UnexpectedEof => {
                        return Break(Ok(StopReason::Eof));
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
    break_condition: Option<&(dyn Sync + Fn() -> bool)>,
) -> ControlFlow<Result<StopReason, io::Error>> {
    write_to_stream(stream, &[], write_timeout, write_interrupt, break_condition).await
}

/// Read a fixed size message from stream.
async fn read_from_stream(
    stream: &mut UnixStream,
    buf: &mut [u8],
    read_timeout: Duration,
    read_interrupt: Duration,
    break_condition: Option<&(dyn Sync + Fn() -> bool)>,
) -> ControlFlow<Result<StopReason, io::Error>> {
    let start = Instant::now();
    if buf.is_empty() {
        return Continue(());
    }
    let mut read_exact = stream.read_exact(buf).fuse();
    loop {
        match Timeout::with_future(read_interrupt, &mut read_exact).await {
            Timeout::Timeout => {
                if let Some(break_condition) = break_condition
                    && break_condition()
                {
                    return Break(Ok(StopReason::Break));
                }
                if Instant::now() - start > read_timeout {
                    return Break(Err(io::Error::other("stream considered abandoned")));
                }
            }
            Timeout::Value(result) => match result {
                Ok(_) => return Continue(()),
                Err(err) => match err.kind() {
                    ErrorKind::BrokenPipe | ErrorKind::UnexpectedEof => {
                        return Break(Ok(StopReason::Eof));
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
    /// Timeout between interrupts when sending incoming messages.
    send_interrupt: Duration,
    /// Timeout between interrupts when receiving outgoing messages.
    receive_interrupt: Duration,
    /// Timeout when writing to stream after which the stream is considered abandoned.
    write_timeout: Duration,
    /// Timeout when reading from a stream after which the stream is considered abandoned.
    /// Write end should ping the stream at a lower rate (write_interrupt) to avoid this
    /// when nothing is sent.
    read_timeout: Duration,
    /// Timeout when forwarding incoming messages, when exceeded reading is stopped.
    send_timeout: Duration,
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
            send_interrupt: Duration::from_millis(200),
            receive_interrupt: Duration::from_millis(200),
            write_timeout: Duration::from_secs(5),
            read_timeout: Duration::from_secs(5),
            send_timeout: Duration::from_secs(5),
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
    sender: ::flume::Sender<Incoming>,
    mut stream: UnixStream,
    config: &ChannelConfig,
) -> Result<StopReason, io::Error> {
    let break_condition: &(dyn Sync + Fn() -> bool) = &|| sender.receiver_count() == 0;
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
            return Ok(StopReason::Break);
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

        let start = Instant::now();
        let mut send = sender.send_async(Incoming(buf.into()));
        loop {
            match Timeout::with_future(config.send_interrupt, &mut send).await {
                Timeout::Timeout => {
                    if sender.receiver_count() == 0 {
                        return Ok(StopReason::Break);
                    }
                    if Instant::now() - start > config.send_timeout {
                        return Err(io::Error::other(format!(
                            "maximum send timeout of {}ms exceeded",
                            config.send_timeout.as_millis()
                        )));
                    }
                }
                Timeout::Value(result) => match result {
                    Ok(_) => break,
                    Err(_) => return Ok(StopReason::Break),
                },
            }
        }
    }
}

/// Outgoing message.
#[derive(Debug, Clone)]
enum Outgoing {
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
    receiver: ::flume::Receiver<Outgoing>,
    mut stream: UnixStream,
    config: &ChannelConfig,
) -> Result<StopReason, io::Error> {
    let break_condition: &(dyn Sync + Fn() -> bool) = &|| receiver.sender_count() == 0;
    let break_condition = Some(break_condition);

    loop {
        let mut recv = receiver.recv_async();
        let message = loop {
            match Timeout::with_future(config.receive_interrupt, &mut recv).await {
                Timeout::Timeout => {
                    if receiver.sender_count() == 0 {
                        return Ok(StopReason::Break);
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
                    Ok(message) => break message,
                    Err(_) => return Ok(StopReason::Break),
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
                return Ok(StopReason::Break);
            }
        }
    }
}

/// Sender used to send outgoing messages.
#[derive(Debug, Clone)]
pub struct OutgoingSender {
    /// Message sender.
    tx: ::flume::Sender<Outgoing>,
    /// Timeout to use.
    timeout: Duration,
}

impl OutgoingSender {
    /// Send a message.
    ///
    /// # Errors
    /// If there are no receivers the message is returned.
    pub fn send(&self, message: Bytes) -> Result<(), Bytes> {
        let mut message = Outgoing::Message(message);
        loop {
            match self.tx.send_timeout(message, self.timeout) {
                Ok(_) => return Ok(()),
                Err(err) => match err {
                    SendTimeoutError::Timeout(msg) => {
                        if self.tx.receiver_count() == 0 {
                            let Outgoing::Message(msg) = msg else {
                                unreachable!()
                            };
                            return Err(msg);
                        }
                        message = msg;
                    }
                    SendTimeoutError::Disconnected(msg) => {
                        let Outgoing::Message(msg) = msg else {
                            unreachable!()
                        };
                        return Err(msg);
                    }
                },
            }
        }
    }

    /// Send a message.
    ///
    /// # Errors
    /// If there are no receivers the message is returned.
    pub async fn send_async(&self, message: Bytes) -> Result<(), Bytes> {
        self.tx
            .send_async(Outgoing::Message(message))
            .await
            .map_err(|err| {
                let Outgoing::Message(message) = err.into_inner() else {
                    unreachable!()
                };

                message
            })
    }

    /// Send a kill message to the channel.
    /// If the message can be sent true is returned.
    pub fn kill_channel(&self) -> bool {
        loop {
            match self.tx.send_timeout(Outgoing::Kill, self.timeout) {
                Ok(_) => return true,
                Err(err) => match err {
                    SendTimeoutError::Timeout(_) => {
                        if self.tx.receiver_count() == 0 {
                            return false;
                        }
                    }
                    SendTimeoutError::Disconnected(_) => return false,
                },
            }
        }
    }

    /// Send a kill message to the channel.
    /// If the message can be sent true is returned.
    pub async fn kill_channel_async(&self) -> bool {
        self.tx.send_async(Outgoing::Kill).await.is_ok()
    }
}

/// Receiver used to receive incoming messages.
#[derive(Debug, Clone)]
pub struct IncomingReceiver {
    /// Message receiver.
    rx: ::flume::Receiver<Incoming>,
    /// Timeout to use.
    timeout: Duration,
}

impl IncomingReceiver {
    /// Receive a message. None if channel is closed.
    pub fn recv(&self) -> Option<Bytes> {
        loop {
            match self.rx.recv_timeout(self.timeout) {
                Ok(Incoming(message)) => return Some(message),
                Err(err) => match err {
                    RecvTimeoutError::Timeout => {
                        if self.rx.sender_count() == 0 {
                            return None;
                        }
                    }
                    RecvTimeoutError::Disconnected => return None,
                },
            }
        }
    }

    /// Receive a message. None if channel is closed.
    pub async fn recv_async(&self) -> Option<Bytes> {
        let Incoming(message) = self.rx.recv_async().await.ok()?;
        Some(message)
    }
}

/// Result of joining ipc channel.
#[derive(Debug)]
pub struct ChannelResult {
    /// Result for reader end.
    pub read_incoming: Result<StopReason, io::Error>,
    /// Result for writer end.
    pub write_outgoing: Result<StopReason, io::Error>,
}

/// Create a channel with unbounded intra-process senders and receivers.
///
/// # Errors
/// If the receiver or sender thread cannot be spawned. Or it the unix stream cannot be cloned.
pub fn unbounded(
    stream: UnixStream,
) -> Result<
    (
        impl Future<Output = ChannelResult>,
        OutgoingSender,
        IncomingReceiver,
    ),
    io::Error,
> {
    let (tx, out_rx) = ::flume::unbounded();
    let (in_tx, rx) = ::flume::unbounded();

    // TODO: Timeouts by config.
    let tx = OutgoingSender {
        tx,
        timeout: Duration::from_millis(200),
    };
    let rx = IncomingReceiver {
        rx,
        timeout: Duration::from_millis(200),
    };

    Ok((
        async move {
            let config = ChannelConfig::new();
            let receiver_stream = stream.clone();
            let writer_stream = stream;
            let recv = receive_incoming(in_tx, receiver_stream, &config);
            let send = send_outgoing(out_rx, writer_stream, &config);
            let (read_incoming, write_outgoing) = ::smol::future::zip(recv, send).await;
            ChannelResult {
                read_incoming,
                write_outgoing,
            }
        },
        tx,
        rx,
    ))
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

        let (channel_a, outgoing, _) = unbounded(stream_a).unwrap();
        let (channel_b, _, incoming) = unbounded(stream_b).unwrap();

        let executor = ::smol::LocalExecutor::new();

        ::smol::block_on(executor.run(async {
            let mut task_a = executor.spawn(channel_a).fuse();
            let mut task_b = executor.spawn(channel_b).fuse();

            outgoing
                .send_async("Hello there!".as_bytes().into())
                .await
                .unwrap();

            let message = incoming.recv_async().await.unwrap();
            let message = String::from_utf8(message.into()).unwrap();

            assert_str_eq!(message, "Hello there!");

            outgoing
                .send_async("Hello there2!".as_bytes().into())
                .await
                .unwrap();

            let message = incoming.recv_async().await.unwrap();
            let message = String::from_utf8(message.into()).unwrap();

            assert_str_eq!(message, "Hello there2!");
            drop((incoming, outgoing));
            ::log::info!("waiting for stop");

            Timeout::with_future(Duration::from_secs(5), &mut task_a)
                .await
                .unwrap();
            Timeout::with_future(Duration::from_secs(5), &mut task_b)
                .await
                .unwrap();
        }));
    }
}
