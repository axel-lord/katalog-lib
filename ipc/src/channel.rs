//! Sync impl.

use ::core::{
    ops::ControlFlow::{self, Break, Continue},
    time::Duration,
};
use ::std::{
    io::{self, ErrorKind, Read, Write},
    os::unix::net::UnixStream,
    sync::Arc,
    time::Instant,
};

use ::bytes::{Bytes, BytesMut};
use ::flume::{RecvTimeoutError, SendTimeoutError};
use ::futures::FutureExt;
use ::smol::Timer;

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
fn write_to_stream(
    stream: &mut UnixStream,
    mut buf: &[u8],
    write_timeout: Duration,
    break_condition: Option<&dyn Fn() -> bool>,
) -> ControlFlow<Result<StopReason, io::Error>> {
    let start = Instant::now();
    loop {
        if buf.is_empty() {
            break Continue(());
        }
        match stream.write(buf) {
            Ok(n) => {
                // Stream not active.
                if n == 0 {
                    return Break(Ok(StopReason::Eof));
                }
                buf = &buf[n..];
            }
            Err(err) => match err.kind() {
                // Timeout or interruption perform checks
                ErrorKind::TimedOut | ErrorKind::Interrupted => {
                    if let Some(break_condition) = break_condition
                        && break_condition()
                    {
                        return Break(Ok(StopReason::Break));
                    }
                    if Instant::now() - start > write_timeout {
                        return Break(Err(io::Error::other("stream considered abandoned")));
                    }
                }
                // Stream is not active.
                ErrorKind::BrokenPipe | ErrorKind::UnexpectedEof => {
                    return Break(Ok(StopReason::Eof));
                }
                _ => return Break(Err(err)),
            },
        }
    }
}

/// Write a message with size 0 to writer
fn ping(
    stream: &mut UnixStream,
    write_timeout: Duration,
    break_condition: Option<&dyn Fn() -> bool>,
) -> ControlFlow<Result<StopReason, io::Error>> {
    write_to_stream(stream, &[], write_timeout, break_condition)
}

/// Read a fixed size message from stream.
fn read_from_stream(
    stream: &mut UnixStream,
    mut buf: &mut [u8],
    read_timeout: Duration,
    break_condition: Option<&dyn Fn() -> bool>,
) -> ControlFlow<Result<StopReason, io::Error>> {
    let start = Instant::now();
    loop {
        if buf.is_empty() {
            break Continue(());
        }
        match stream.read(buf) {
            Ok(n) => {
                // Stream not active.
                if n == 0 {
                    return Break(Ok(StopReason::Eof));
                }
                buf = &mut buf[n..];
            }
            Err(err) => match err.kind() {
                // Timeout or interruption perform checks
                ErrorKind::TimedOut | ErrorKind::Interrupted => {
                    if let Some(break_condition) = break_condition
                        && break_condition()
                    {
                        return Break(Ok(StopReason::Break));
                    }
                    if Instant::now() - start > read_timeout {
                        return Break(Err(io::Error::other("stream considered abandoned")));
                    }
                }
                // Stream is not active.
                ErrorKind::BrokenPipe | ErrorKind::UnexpectedEof => {
                    return Break(Ok(StopReason::Eof));
                }
                _ => return Break(Err(err)),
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
    max_received_size: u64,
    /// Max sent message size.
    max_sent_size: u64,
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
            max_received_size: u64::from_be_bytes([0, 0, 0, 0, 255, 255, 255, 255]),
            max_sent_size: u64::from_be_bytes([0, 0, 0, 0, 255, 255, 255, 255]),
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
fn receive_incoming(
    sender: ::flume::Sender<Incoming>,
    mut stream: UnixStream,
    config: &ChannelConfig,
) -> Result<StopReason, io::Error> {
    stream.set_read_timeout(Some(config.read_interrupt))?;
    let break_condition: &dyn Fn() -> bool = &|| sender.receiver_count() == 0;
    let break_condition = Some(break_condition);

    let mut buf = [0u8; size_of::<u64>()];
    loop {
        if let Break(result) =
            read_from_stream(&mut stream, &mut buf, config.read_timeout, break_condition)
        {
            return result;
        }

        let message_size = u64::from_le_bytes(buf);

        // Stop message magic number.
        if message_size == u64::MAX {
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

        if let Break(result) =
            read_from_stream(&mut stream, &mut buf, config.read_timeout, break_condition)
        {
            return result;
        }

        let mut message = Incoming(buf.into());
        let start = Instant::now();
        loop {
            match sender.send_timeout(message, config.send_interrupt) {
                Ok(()) => break,
                Err(err) => {
                    if sender.receiver_count() == 0 {
                        return Ok(StopReason::Eof);
                    }
                    if Instant::now().duration_since(start) > config.send_timeout {
                        return Err(io::Error::other(format!(
                            "maximum send timeout of {}ms exceeded",
                            config.send_timeout.as_millis()
                        )));
                    }
                    message = err.into_inner();
                }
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
fn send_outgoing(
    receiver: ::flume::Receiver<Outgoing>,
    mut stream: UnixStream,
    config: &ChannelConfig,
) -> Result<StopReason, io::Error> {
    stream.set_write_timeout(Some(config.write_interrupt))?;
    let break_condition: &dyn Fn() -> bool = &|| receiver.sender_count() == 0;
    let break_condition = Some(break_condition);

    loop {
        let message = loop {
            match receiver.recv_timeout(config.receive_interrupt) {
                Ok(message) => break message,
                Err(_err) => {
                    if receiver.sender_count() == 0 {
                        return Ok(StopReason::Break);
                    }
                    if let Break(result) = ping(&mut stream, config.write_timeout, break_condition)
                    {
                        return result;
                    }
                }
            }
        };

        match message {
            Outgoing::Message(message) => {
                let message_size: u64 = message.len().try_into().map_err(io::Error::other)?;

                // Reject large messages.
                if message_size > config.max_sent_size {
                    return Err(io::Error::other("message size too large"));
                }

                let buf = message_size.to_le_bytes();
                if let Break(result) =
                    write_to_stream(&mut stream, &buf, config.write_timeout, break_condition)
                {
                    return result;
                }

                // No need to write message if zero-sized.
                if message_size == 0 {
                    continue;
                }

                if let Break(result) =
                    write_to_stream(&mut stream, &message, config.write_timeout, break_condition)
                {
                    return result;
                }
            }
            Outgoing::Kill => {
                let message = &u64::MAX.to_le_bytes();
                if let Break(result) =
                    write_to_stream(&mut stream, message, config.write_timeout, break_condition)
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

impl ChannelResult {
    /// Create an empty channel result.
    /// Fields are set to ok with a stop-reason of break.
    const fn empty_val() -> Self {
        ChannelResult {
            read_incoming: Ok(StopReason::Break),
            write_outgoing: Ok(StopReason::Break),
        }
    }
}

/// Channel handle.
#[derive(Debug)]
pub struct Channel {
    /// Result mutex, channel is finished when available..
    result: Arc<::smol::lock::Mutex<ChannelResult>>,
}

impl Channel {
    /// Create a channel with unbounded intra-process senders and receivers.
    ///
    /// # Errors
    /// If the receiver or sender thread cannot be spawned. Or it the unix stream cannot be cloned.
    pub fn unbounded(
        stream: UnixStream,
    ) -> Result<(Self, OutgoingSender, IncomingReceiver), io::Error> {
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

        let result = Arc::new(::smol::lock::Mutex::new(ChannelResult::empty_val()));

        let config = Arc::new(ChannelConfig::new());

        let receiver_stream = stream.try_clone()?;
        let receiver_config = Arc::clone(&config);

        let receiver_handle = ::std::thread::Builder::new()
            .name("ipc-receiver".into())
            .spawn(move || receive_incoming(in_tx, receiver_stream, &receiver_config))?;

        let writer_stream = stream;
        let writer_config = config;

        let mut lock = result
            .try_lock_arc()
            .ok_or_else(|| io::Error::other("failed to aquire result lock"))?;

        ::std::thread::Builder::new()
            .name("ipc-sender".into())
            .spawn(move || {
                let write_outgoing = send_outgoing(out_rx, writer_stream, &writer_config);
                match receiver_handle.join() {
                    Ok(read_incoming) => {
                        *lock = ChannelResult {
                            read_incoming,
                            write_outgoing,
                        }
                    }
                    Err(payload) => ::std::panic::resume_unwind(payload),
                }
            })?;

        let channel = Channel { result };

        Ok((channel, tx, rx))
    }

    /// Wait for channels to close by themselves and get results.
    pub fn join(self) -> ChannelResult {
        let mut lock = self.result.lock_blocking();
        ::core::mem::replace(&mut lock, ChannelResult::empty_val())
    }

    /// Wait for channels to close by themselves and get results.
    pub async fn join_async(self) -> ChannelResult {
        let mut lock = self.result.lock().await;
        ::core::mem::replace(&mut lock, ChannelResult::empty_val())
    }

    /// Wait for channels to close or timeout. If the timeout is reached
    /// None is returned.
    pub fn join_timeout(self, timeout: Duration) -> Option<ChannelResult> {
        ::smol::block_on(::smol::future::or(
            self.join_async().map(Some),
            Timer::after(timeout).map(|_| None),
        ))
    }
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

        let (channel_a, outgoing, _) = Channel::unbounded(stream_a).unwrap();
        let (channel_b, _, incoming) = Channel::unbounded(stream_b).unwrap();
        outgoing.send("Hello there!".as_bytes().into()).unwrap();

        let message = incoming.recv().unwrap();
        let message = String::from_utf8(message.into()).unwrap();

        assert_str_eq!(message, "Hello there!");

        outgoing.send("Hello there2!".as_bytes().into()).unwrap();

        let message = incoming.recv().unwrap();
        let message = String::from_utf8(message.into()).unwrap();

        assert_str_eq!(message, "Hello there2!");
        drop((incoming, outgoing));
        ::log::info!("waiting for stop");

        channel_a.join_timeout(Duration::from_secs(5)).unwrap();
        channel_b.join_timeout(Duration::from_secs(5)).unwrap();
    }
}
