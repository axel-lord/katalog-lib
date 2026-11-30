//! Async implementation.

use ::core::{ops::ControlFlow, pin::pin, time::Duration};
use ::std::io::ErrorKind;

use ::futures::{FutureExt, select};
use ::smol::{
    Timer,
    io::{AsyncReadExt, AsyncWriteExt},
    net::unix::UnixStream,
    stream::StreamExt,
};

/// Write a message to a unix stream.
async fn write_message(writer: &mut UnixStream, message: &[u8]) -> Result<(), ::smol::io::Error> {
    let payload_size = message.len().to_le_bytes();
    writer.write_all(&payload_size).await?;
    writer.write_all(message).await?;
    writer.flush().await
}

/// Write a zero sized message to stream.
async fn write_ping(writer: &mut UnixStream) -> Result<(), ::smol::io::Error> {
    let msg = 0u64.to_le_bytes();
    writer.write_all(&msg).await?;
    writer.flush().await
}

/// Read a message from a unix stream.
async fn read_message(
    reader: &mut UnixStream,
    payload_size: usize,
) -> Result<Box<[u8]>, ::smol::io::Error> {
    let mut buf = vec![0u8; payload_size];
    reader.read_exact(&mut buf).await?;
    Ok(buf.into_boxed_slice())
}

/// Read the size of a payload.
async fn read_payload_size(reader: &mut UnixStream) -> Result<u64, ::smol::io::Error> {
    let mut payload_size = [0u8; size_of::<u64>()];
    reader.read_exact(&mut payload_size).await?;
    Ok(u64::from_le_bytes(payload_size))
}

/// Receive a message with a timeout checking for sender count.
async fn checked_recv(outgoing: &::flume::Receiver<OutgoingMessage>) -> Option<OutgoingMessage> {
    let mut recv = outgoing.recv_async();
    loop {
        let mut timeout = FutureExt::fuse(Timer::after(Duration::from_secs(1)));
        select! {
            msg = recv => return msg.ok(),
            _ = timeout => {},
        }

        if outgoing.sender_count() == 0 {
            return None;
        }
    }
}

/// Send a message with a timeout checking for receiver count.
async fn checked_send(incoming: &::flume::Sender<IncomingMessage>, msg: IncomingMessage) -> bool {
    let mut send = incoming.send_async(msg);
    loop {
        let mut timeout = FutureExt::fuse(Timer::after(Duration::from_secs(1)));
        select! {
            result = send => return result.is_ok(),
            _ = timeout =>  {},
        }
        if incoming.receiver_count() == 0 {
            return false;
        }
    }
}

/// Messages received on ipc channel.
#[derive(Debug, Clone)]
struct IncomingMessage(Box<[u8]>);

/// Messages sent to ipc channel.
#[derive(Debug, Clone)]
struct OutgoingMessage(Box<[u8]>);

/// Sender used to send ipc messages to a channel.
#[derive(Debug, Clone)]
pub struct Sender {
    /// Wrapped sender.
    tx: ::flume::Sender<OutgoingMessage>,
}

impl Sender {
    /// Send a message.
    ///
    /// # Errors
    /// If th message cannot be sent it is returned
    /// as the error variant.
    pub fn send(&self, msg: Box<[u8]>) -> Result<(), Box<[u8]>> {
        self.tx
            .send(OutgoingMessage(msg))
            .map_err(::flume::SendError::into_inner)
            .map_err(|OutgoingMessage(msg)| msg)
    }

    /// Send a message.
    ///
    /// # Errors
    /// If th message cannot be sent it is returned
    /// as the error variant.
    pub async fn send_async(&self, msg: Box<[u8]>) -> Result<(), Box<[u8]>> {
        self.tx
            .send_async(OutgoingMessage(msg))
            .await
            .map_err(::flume::SendError::into_inner)
            .map_err(|OutgoingMessage(msg)| msg)
    }
}

/// Receiver used to receive ipc messages from a channel.
#[derive(Debug, Clone)]
pub struct Receiver {
    /// Wrapped receiver.
    rx: ::flume::Receiver<IncomingMessage>,
}

impl Receiver {
    /// Receive a message.
    ///
    /// Returns None if channel is closed.
    pub fn recv(&self) -> Option<Box<[u8]>> {
        self.rx.recv().ok().map(|IncomingMessage(msg)| msg)
    }

    /// Receive a messag. If the message is zero sized try againe.
    ///
    /// Returns None if channel is closed.
    pub fn recv_sized(&self) -> Option<Box<[u8]>> {
        loop {
            let message = self.recv()?;
            if !message.is_empty() {
                return Some(message);
            }
        }
    }

    /// Receive a message.
    ///
    /// Returns None if channel is closed.
    pub async fn recv_async(&self) -> Option<Box<[u8]>> {
        self.rx
            .recv_async()
            .await
            .ok()
            .map(|IncomingMessage(msg)| msg)
    }

    /// Receive a message. If the message is zero sized try again.
    ///
    /// Returns None if channel is closed.
    pub async fn recv_sized_async(&self) -> Option<Box<[u8]>> {
        loop {
            let message = self.recv_async().await?;
            if !message.is_empty() {
                return Some(message);
            }
        }
    }
}

/// Errors which may end managing a connection.
#[derive(Debug, ::thiserror::Error)]
pub enum ConnectionError {
    ///An incoming read failed.
    #[error("read from socket failed, {0}")]
    Read(::smol::io::Error),
    /// An outgoing write failed.
    #[error("read wrtie to failed, {0}")]
    Write(::smol::io::Error),
    /// The other end attempted to send a
    /// message exceeding the max size.
    #[error("received message of size {payload_size} exceeds maximum message size")]
    TooLarge {
        /// Size of the message the other end attempted to send.
        payload_size: u64,
    },
}

/// Ipc channel connection.
#[derive(Debug)]
pub struct Connection {
    /// Where to send incoming messages.
    incoming: ::flume::Sender<IncomingMessage>,
    /// Where to receive outgoing messages from.
    outgoing: ::flume::Receiver<OutgoingMessage>,
    /// Unix stream in use.
    stream: UnixStream,
}

impl Connection {
    /// Create an unbounded connection.
    pub fn unbounded(stream: UnixStream) -> (Self, Sender, Receiver) {
        Self::builder().bind(stream)
    }

    /// Create a connection builder.
    pub const fn builder() -> ConnectionBuilder {
        ConnectionBuilder {
            in_cap: None,
            out_cap: None,
        }
    }

    /// Process incoming and outgoing messages.
    ///
    /// # Errors
    /// If read or write errors occur on the socket which are
    /// not due to the pipe being broken.
    pub async fn manage(self) -> Result<(), ConnectionError> {
        let Self {
            incoming,
            outgoing,
            stream,
        } = self;

        let mut stream = Stream::from(stream);

        match stream.outer_loop(incoming, outgoing).await {
            OuterLoopResult::Closed => Ok(()),
            OuterLoopResult::SizeError { payload_size } => {
                Err(ConnectionError::TooLarge { payload_size })
            }
            OuterLoopResult::WriteError(error) => {
                if matches!(error.kind(), ErrorKind::BrokenPipe) {
                    Ok(())
                } else {
                    Err(ConnectionError::Write(error))
                }
            }
            OuterLoopResult::ReadError(error) => {
                if matches!(
                    error.kind(),
                    ErrorKind::BrokenPipe | ErrorKind::UnexpectedEof
                ) {
                    Ok(())
                } else {
                    Err(ConnectionError::Read(error))
                }
            }
        }
    }
}

/// Builder used to configure connection before creation.
#[derive(Debug, Default)]
pub struct ConnectionBuilder {
    /// Bound of incoming channel (messages received by connection).
    in_cap: Option<usize>,
    /// Bound of outgoing channel (messages sent by channel).
    out_cap: Option<usize>,
}

impl ConnectionBuilder {
    /// Set capacity of intra process channel used to send outgoing messages.
    pub const fn outgoing_capacity(self, cap: usize) -> Self {
        Self {
            out_cap: Some(cap),
            ..self
        }
    }

    /// Set capacity of intra process channel used to receive incoming messages.
    pub const fn incoming_capacity(self, cap: usize) -> Self {
        Self {
            in_cap: Some(cap),
            ..self
        }
    }

    /// Build connection.
    pub fn bind(self, stream: UnixStream) -> (Connection, Sender, Receiver) {
        let Self { in_cap, out_cap } = self;

        let (incoming, rx) = if let Some(cap) = in_cap {
            ::flume::bounded(cap)
        } else {
            ::flume::unbounded()
        };
        let (tx, outgoing) = if let Some(cap) = out_cap {
            ::flume::bounded(cap)
        } else {
            ::flume::unbounded()
        };

        (
            Connection {
                incoming,
                outgoing,
                stream,
            },
            Sender { tx },
            Receiver { rx },
        )
    }
}
/// Collection of reader and writer pair.
#[derive(Debug, Clone)]
struct Stream {
    /// Reader socket.
    reader: UnixStream,
    /// Writer socket.
    writer: UnixStream,
}

impl Stream {
    /// Inner loop, listening for payload size, and
    /// sending outgoing requests.
    async fn inner_loop(
        &mut self,
        outgoing: &::flume::Receiver<OutgoingMessage>,
        ping: &mut Timer,
    ) -> InnerLoopResult {
        let Self { reader, writer } = self;
        let mut read = pin!(read_payload_size(reader).fuse());

        loop {
            let mut recv = pin!(checked_recv(outgoing).fuse());
            let mut ping = FutureExt::fuse(ping.next());
            let action = select! {
                payload_size = read => ControlFlow::Break(payload_size),
                message = recv => ControlFlow::Continue(message),
                _ = ping => {
                    if let Err(err) = write_ping(writer).await {
                        return InnerLoopResult::WriteError(err);
                    }
                    continue;
                },
            };
            match action {
                ControlFlow::Break(read) => {
                    return match read {
                        Ok(payload_size) => InnerLoopResult::Continue { payload_size },
                        Err(err) => InnerLoopResult::ReadError(err),
                    };
                }
                ControlFlow::Continue(outgoing) => match outgoing {
                    Some(OutgoingMessage(message)) => {
                        if let Err(err) = write_message(writer, &message).await {
                            return InnerLoopResult::WriteError(err);
                        }
                    }
                    None => {
                        return match read.await {
                            Ok(payload_size) => InnerLoopResult::StopOutgoing { payload_size },
                            Err(err) => InnerLoopResult::ReadError(err),
                        };
                    }
                },
            }
        }
    }

    /// Outer loop, runs inner loop and listens for incoming messages.
    async fn outer_loop(
        &mut self,
        incoming: ::flume::Sender<IncomingMessage>,
        outgoing: ::flume::Receiver<OutgoingMessage>,
    ) -> OuterLoopResult {
        let mut state = OuterLoopState::Duplex(Some(incoming), outgoing);
        let mut ping = Timer::interval(Duration::from_millis(200));

        loop {
            let payload_size = match state {
                OuterLoopState::Duplex(incoming, outgoing) => {
                    match self.inner_loop(&outgoing, &mut ping).await {
                        InnerLoopResult::WriteError(error) => {
                            return OuterLoopResult::WriteError(error);
                        }
                        InnerLoopResult::ReadError(error) => {
                            return OuterLoopResult::ReadError(error);
                        }
                        InnerLoopResult::Continue { payload_size } => {
                            state = OuterLoopState::Duplex(incoming, outgoing);
                            payload_size
                        }
                        InnerLoopResult::StopOutgoing { payload_size } => {
                            state = OuterLoopState::ReadOnly(incoming);
                            ::log::info!("state <- ReadOnly");
                            if let Err(err) = self.writer.shutdown(::std::net::Shutdown::Write) {
                                return OuterLoopResult::WriteError(err);
                            }
                            payload_size
                        }
                    }
                }
                OuterLoopState::ReadOnly(incoming) => {
                    state = OuterLoopState::ReadOnly(incoming);
                    let Self { reader, writer } = self;

                    let mut read = pin!(read_payload_size(reader).fuse());

                    let result = loop {
                        let mut ping = FutureExt::fuse(ping.next());
                        select! {
                            payload_size = read => break payload_size,
                            _ = ping => {
                                if let Err(err) = write_ping(writer).await {
                                    return OuterLoopResult::WriteError(err);
                                }
                            }
                        }
                    };

                    match result {
                        Ok(payload_size) => payload_size,
                        Err(err) => return OuterLoopResult::ReadError(err),
                    }
                }
            };

            if payload_size == u64::MAX {
                ::log::info!("stream kill signal received");
                return OuterLoopResult::Closed;
            }

            let Ok(payload_size) = usize::try_from(payload_size) else {
                return OuterLoopResult::SizeError { payload_size };
            };

            let message = match read_message(&mut self.reader, payload_size).await {
                Ok(message) => message,
                Err(err) => return OuterLoopResult::ReadError(err),
            };

            if let Some(incoming) = state.incoming()
                && checked_send(incoming, IncomingMessage(message)).await
            {
                continue;
            }

            state.close_incoming();
            if matches!(state, OuterLoopState::ReadOnly(..)) {
                return OuterLoopResult::Closed;
            }
            ::log::warn!("received ipc message with no incoming channel available");
        }
    }
}

impl From<UnixStream> for Stream {
    fn from(value: UnixStream) -> Self {
        Self {
            reader: value.clone(),
            writer: value,
        }
    }
}

/// The result of running the inner loop.
/// Listening for message starts and otgoing requests.
#[derive(Debug)]
enum InnerLoopResult {
    /// Error which occured while trying to write outgoing message.
    WriteError(::smol::io::Error),
    /// Error which occured while reading payload size.
    ReadError(::smol::io::Error),
    /// Payload size was read, further outgoing messages may be sent.
    Continue {
        /// Size of next incoming message.
        payload_size: u64,
    },
    /// Payload size was read, and no further outgoing messages will be sent.
    StopOutgoing {
        /// Size of next incoming message.
        payload_size: u64,
    },
}

/// State of the outer loop.
#[derive(Debug, Clone)]
enum OuterLoopState {
    /// Listen for incoming messages and send outgoing.
    Duplex(
        Option<::flume::Sender<IncomingMessage>>,
        ::flume::Receiver<OutgoingMessage>,
    ),
    /// Only listen for incoming messages.
    ReadOnly(Option<::flume::Sender<IncomingMessage>>),
}

impl OuterLoopState {
    /// Get sender for incoming messages.
    const fn incoming(&self) -> Option<&::flume::Sender<IncomingMessage>> {
        match self {
            OuterLoopState::Duplex(sender, _) => sender.as_ref(),
            OuterLoopState::ReadOnly(sender) => sender.as_ref(),
        }
    }

    /// Set incoming sender to None.
    fn close_incoming(&mut self) {
        *match self {
            OuterLoopState::Duplex(sender, _) => sender,
            OuterLoopState::ReadOnly(sender) => sender,
        } = None;
    }
}

/// The result of running the outer loop.
/// Running inner loop and listening for incoming messages.
#[derive(Debug)]
enum OuterLoopResult {
    /// Both the incoming and outgoinf intra-process channels were closed, or
    /// stream kill signal was received.
    Closed,
    /// The size of a received message was too large.
    SizeError {
        /// The size of the message that was to be received.
        payload_size: u64,
    },
    /// An error occured writing to the ipc-channel.
    WriteError(::smol::io::Error),
    /// An error occured reading from the ipc-channel.
    ReadError(::smol::io::Error),
}

#[cfg(test)]
mod tests {
    use ::core::time::Duration;

    use ::pretty_assertions::*;
    use ::smol::{LocalExecutor, Timer, block_on, future::FutureExt};

    use super::*;

    async fn timeout<T>(seconds: u64) -> T {
        Timer::after(Duration::from_secs(seconds)).await;
        panic!("timout of {seconds} seconds ran out")
    }

    #[test]
    fn simple_message() {
        _ = ::env_logger::builder()
            .filter_level(::log::LevelFilter::Info)
            .is_test(true)
            .try_init();
        let executor = LocalExecutor::new();
        block_on(executor.run(async {
            let (stream_a, stream_b) = ::smol::net::unix::UnixStream::pair().unwrap();
            let (channel_a, outgoing, _) = Connection::unbounded(stream_a);
            let (channel_b, _, incoming) = Connection::unbounded(stream_b);

            let task_a = executor.spawn(channel_a.manage());
            let task_b = executor.spawn(channel_b.manage());

            outgoing
                .send_async("Hello there!".as_bytes().into())
                .await
                .unwrap();

            let message = incoming.recv_sized_async().await.unwrap();
            let message = String::from_utf8(message.into_vec()).unwrap();

            assert_str_eq!(message, "Hello there!");

            outgoing
                .send_async("Hello there2!".as_bytes().into())
                .await
                .unwrap();

            let message = incoming.recv_sized_async().await.unwrap();
            let message = String::from_utf8(message.into_vec()).unwrap();

            assert_str_eq!(message, "Hello there2!");

            ::log::info!(
                "out tx {}, rx {}",
                outgoing.tx.sender_count(),
                outgoing.tx.receiver_count()
            );
            ::log::info!(
                "in tx {}, rx {}",
                incoming.rx.sender_count(),
                incoming.rx.receiver_count()
            );

            ::log::info!("dropping channels");
            drop((incoming, outgoing));

            ::log::info!("waiting for stop");

            task_a.or(timeout(2)).await.unwrap();
            task_b.or(timeout(2)).await.unwrap();
        }));
    }
}
