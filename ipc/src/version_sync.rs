//! Sync impl.

use ::core::{
    mem,
    ops::ControlFlow::{self, Break, Continue},
    time::Duration,
};
use ::std::{
    io::{ErrorKind, Read, Write},
    os::unix::net::UnixStream,
    sync::Arc,
    time::Instant,
};

/// Incoming message.
#[derive(Debug, Clone)]
pub struct Incoming(pub Box<[u8]>);

/// Receive incoming messages forwarding them through `sender`.
///
/// # Errors
/// If the received message is too large, or an io error occurs on the stream.
pub fn receive_incoming(
    sender: ::flume::Sender<Incoming>,
    mut stream: UnixStream,
) -> Result<(), ::std::io::Error> {
    /// Read a fixed size message from stream.
    fn read_stream(
        stream: &mut UnixStream,
        mut buf: &mut [u8],
        sender: &::flume::Sender<Incoming>,
    ) -> ControlFlow<Result<(), ::std::io::Error>> {
        loop {
            if buf.is_empty() {
                break Continue(());
            }
            match stream.read(buf) {
                Ok(n) => {
                    // Stream not active.
                    if n == 0 {
                        return Break(Ok(()));
                    }
                    buf = &mut buf[n..];
                }
                Err(err) => match err.kind() {
                    // Timeout or interruption perform checks
                    ErrorKind::TimedOut | ErrorKind::Interrupted => {
                        if sender.receiver_count() == 0 {
                            return Break(Ok(()));
                        }
                    }
                    // Stream is not active.
                    ErrorKind::BrokenPipe | ErrorKind::UnexpectedEof => {
                        return Break(Ok(()));
                    }
                    _ => return Break(Err(err)),
                },
            }
        }
    }

    // TODO: Read timeout by config.
    stream.set_read_timeout(Some(Duration::from_millis(200)))?;

    let mut buf = [0u8; size_of::<u64>()];
    loop {
        if let Break(result) = read_stream(&mut stream, &mut buf, &sender) {
            return result;
        }

        let message_size = u64::from_le_bytes(buf);

        // Stop message magic number.
        if message_size == u64::MAX {
            return Ok(());
        }

        // Reject large messages.
        // TODO: Max message size by config.
        if message_size > u32::MAX.into() {
            return Err(::std::io::Error::other("message size too large"));
        }

        // Do not bother reading further if pinged.
        if message_size == 0 {
            continue;
        }

        let message_size = message_size.try_into().map_err(::std::io::Error::other)?;
        let mut buf = vec![0; message_size];

        if let Break(result) = read_stream(&mut stream, &mut buf, &sender) {
            return result;
        }

        let mut message = Incoming(buf.into_boxed_slice());
        let start = Instant::now();
        loop {
            // TODO: Send timeout by config.
            match sender.send_timeout(message, Duration::from_millis(200)) {
                Ok(()) => break,
                Err(err) => {
                    // TODO: absolute timeout byconfig.
                    if sender.receiver_count() == 0
                        || Instant::now().duration_since(start) > Duration::from_secs(5)
                    {
                        return Ok(());
                    }
                    message = err.into_inner();
                }
            }
        }
    }
}

/// Outgoing message.
#[derive(Debug, Clone)]
pub enum Outgoing {
    /// Send bytes as a message.
    Message(Box<[u8]>),
    /// Kill the channel.
    Kill,
}

/// Push outgoing messages to stream receiving them from `receiver`.
///
/// # Errors
/// If the message to send is too large, or an io error occurs on the stream.
pub fn send_outgoing(
    receiver: ::flume::Receiver<Outgoing>,
    mut stream: UnixStream,
) -> Result<(), ::std::io::Error> {
    /// Write a fixed size message to stream.
    fn write_stream(
        stream: &mut UnixStream,
        mut buf: &[u8],
        receiver: &::flume::Receiver<Outgoing>,
    ) -> ControlFlow<Result<(), ::std::io::Error>> {
        loop {
            if buf.is_empty() {
                break Continue(());
            }
            match stream.write(buf) {
                Ok(n) => {
                    // Stream not active.
                    if n == 0 {
                        return Break(Ok(()));
                    }
                    buf = &buf[n..];
                }
                Err(err) => match err.kind() {
                    // Timeout or interruption perform checks
                    ErrorKind::TimedOut | ErrorKind::Interrupted => {
                        if receiver.sender_count() == 0 {
                            return Break(Ok(()));
                        }
                    }
                    // Stream is not active.
                    ErrorKind::BrokenPipe | ErrorKind::UnexpectedEof => {
                        return Break(Ok(()));
                    }
                    _ => return Break(Err(err)),
                },
            }
        }
    }

    // TODO: Write timeot by config.
    stream.set_write_timeout(Some(Duration::from_millis(200)))?;

    loop {
        let start = Instant::now();
        let message = loop {
            // TODO: Receive timeout by config.
            match receiver.recv_timeout(Duration::from_millis(200)) {
                Ok(message) => break message,
                Err(_err) => {
                    // TODO: absolute timeout by config.
                    if receiver.sender_count() == 0
                        || Instant::now().duration_since(start) > Duration::from_secs(5)
                    {
                        return Ok(());
                    }
                }
            }
        };

        match message {
            Outgoing::Message(message) => {
                let message_size: u64 =
                    message.len().try_into().map_err(::std::io::Error::other)?;

                // Reject large messages.
                // TODO: Max message size by config.
                if message_size > u32::MAX.into() {
                    return Err(::std::io::Error::other("message size too large"));
                }

                let buf = message_size.to_le_bytes();
                if let Break(result) = write_stream(&mut stream, &buf, &receiver) {
                    return result;
                }

                // No need to write message if zero-sized.
                if message_size == 0 {
                    continue;
                }

                if let Break(result) = write_stream(&mut stream, &message, &receiver) {
                    return result;
                }
            }
            Outgoing::Kill => {
                let message = &u64::MAX.to_le_bytes();
                if let Break(result) = write_stream(&mut stream, message, &receiver) {
                    return result;
                }
                // Exit after sending kill command.
                return Ok(());
            }
        }
    }
}

/// Result of joining ipc channel.
#[derive(Debug)]
pub struct ChannelResult {
    /// Result for reader end.
    pub read_incoming: Result<(), ::std::io::Error>,
    /// Result for writer end.
    pub write_outgoinf: Result<(), ::std::io::Error>,
}

/// Channel handle.
#[derive(Debug)]
pub struct Channel {
    /// Result mutex, channel is finished when available..
    result: Arc<::smol::lock::Mutex<ChannelResult>>,
}

impl Channel {
    /// Wait for channels to close by themselves and get results.
    pub fn join(self) -> ChannelResult {
        let mut lock = self.result.lock_blocking();
        ::core::mem::replace(
            &mut lock,
            ChannelResult {
                read_incoming: Ok(()),
                write_outgoinf: Ok(()),
            },
        )
    }

    /// Wait for channels to close by themselves and get results.
    pub async fn join_async(self) -> ChannelResult {
        let mut lock = self.result.lock().await;
        ::core::mem::replace(
            &mut lock,
            ChannelResult {
                read_incoming: Ok(()),
                write_outgoinf: Ok(()),
            },
        )
    }
}
