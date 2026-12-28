//! Ipc connections sending a single message.

use ::std::{path::Path, rc::Rc};

use ::async_executor::LocalExecutor;
use ::async_net::unix::UnixStream;

use crate::{
    Message,
    channel::{self, Channel},
    error::SerializeMessageError,
    util::KeySizeError,
};

/// Errors encountered sending a oneshot message.
#[derive(Debug, ::thiserror::Error)]
pub enum OneshotError<K, T> {
    /// [UnixStream::connect] errored.
    #[error("could not connect to listener\n{0}")]
    Connect(::std::io::Error),
    /// The key of the given message was too large.
    #[error(transparent)]
    KeySize(#[from] KeySizeError),
    /// The message could not be sent.
    #[error("could not send message")]
    Send(Message<K, T>),
    /// An error was encountered writing to the ipc channel.
    #[error("error while writing to channel\n{0}")]
    Write(::std::io::Error),
}

/// Send a single message to an ipc listener at the given path, expecting no response.
///
/// # Errors
/// See [OneshotError].
pub async fn oneshot<K, T>(path: &Path, message: Message<K, T>) -> Result<(), OneshotError<K, T>>
where
    K: AsRef<[u8]>,
    T: AsRef<[u8]>,
{
    let message_bytes = message.concat()?;

    let stream = UnixStream::connect(path)
        .await
        .map_err(OneshotError::Connect)?;
    let Channel {
        read_incoming,
        write_outgoing,
        handle,
    } = channel::new_channel(stream, Rc::default());

    let ex = LocalExecutor::new();

    let incoming = handle.incoming();
    let outgoing = handle.outgoing();

    if outgoing
        .send_raw(channel::Outgoing::Message(message_bytes))
        .is_err()
    {
        return Err(OneshotError::Send(message));
    }
    _ = outgoing.kill_channel();

    let _discard_incoming = ex.spawn(async move { while incoming.recv().await.is_some() {} });
    let _read_incoming = ex.spawn(read_incoming);

    ex.run(write_outgoing).await.map_err(OneshotError::Write)?;
    Ok(())
}

#[cfg(feature = "serde")]
/// Errors encountered sending a serialized oneshot message.
#[derive(Debug, ::thiserror::Error)]
pub enum OneshotSerializedError<K, T> {
    /// [UnixStream::connect] errored.
    #[error("could not connect to listener\n{0}")]
    Connect(::std::io::Error),
    /// The message could not be serialized.
    #[error(transparent)]
    SerializeMessage(#[from] SerializeMessageError),
    /// The message could not be sent.
    #[error("could not send message")]
    Send(Message<K, T>),
    /// An error was encountered writing to the ipc channel.
    #[error("error while writing to channel\n{0}")]
    Write(::std::io::Error),
}

#[cfg(feature = "serde")]
/// Send a single serialized message to an ipc listener at the given path, expecting no response.
///
/// # Errors
/// See [OneshotSerializedError].
pub async fn oneshot_serialized<K, T>(
    path: &Path,
    message: Message<K, T>,
) -> Result<(), OneshotSerializedError<K, T>>
where
    K: AsRef<[u8]>,
    T: ::serde::Serialize,
{
    let message_bytes = message.serialized()?;

    let stream = UnixStream::connect(path)
        .await
        .map_err(OneshotSerializedError::Connect)?;
    let Channel {
        read_incoming,
        write_outgoing,
        handle,
    } = channel::new_channel(stream, Rc::default());

    let ex = LocalExecutor::new();

    let incoming = handle.incoming();
    let outgoing = handle.outgoing();

    if outgoing
        .send_raw(channel::Outgoing::Message(message_bytes))
        .is_err()
    {
        return Err(OneshotSerializedError::Send(message));
    }
    _ = outgoing.kill_channel();

    let _discard_incoming = ex.spawn(async move { while incoming.recv().await.is_some() {} });
    let _read_incoming = ex.spawn(read_incoming);

    ex.run(write_outgoing)
        .await
        .map_err(OneshotSerializedError::Write)?;
    Ok(())
}
