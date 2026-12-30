//! Ipc connections sending a single message.

use ::std::{path::Path, rc::Rc};

use ::async_executor::LocalExecutor;
use ::async_net::unix::UnixStream;

use crate::{
    channel::{self, Channel},
    message::SealedMessage,
    util::KeySizeError,
};

/// Errors encountered sending a oneshot message.
#[derive(Debug, ::thiserror::Error)]
pub enum OneshotError {
    /// [UnixStream::connect] errored.
    #[error("could not connect to listener\n{0}")]
    Connect(::std::io::Error),
    /// The key of the given message was too large.
    #[error(transparent)]
    KeySize(#[from] KeySizeError),
    /// The message could not be sent.
    #[error("could not send message")]
    Send(SealedMessage),
    /// An error was encountered writing to the ipc channel.
    #[error("error while writing to channel\n{0}")]
    Write(::std::io::Error),
}

/// Send a single message to an ipc listener at the given path, expecting no response.
///
/// # Errors
/// See [OneshotError].
pub async fn oneshot(path: &Path, message: SealedMessage) -> Result<(), OneshotError> {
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
        .send_raw(channel::Outgoing::Message(message.content.clone()))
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

#[cfg(test)]
mod tests {
    use ::core::time::Duration;

    use ::async_executor::LocalExecutor;
    use ::async_io::{Timer, block_on};
    use ::katalog_lib_test_help::{Tempdir, init_log};
    use ::katalog_lib_timeout::TimeoutExt;
    use ::katalog_lib_unsync::SharedDeque;

    use crate::{Dispatcher, Message, message::SealedMessage, oneshot};

    #[test]
    fn single_oneshot() {
        init_log();

        let dir = Tempdir::new();
        let path = dir.join("listener.sock");
        let (tx, rx) = SharedDeque::pair();
        let ex = LocalExecutor::new();

        let (listen, _) = Dispatcher::builder()
            .handler(|r| {
                r.key("recv").handler(async move |message| {
                    tx.push_back(message.body);
                })
            })
            .finish()
            .listen_at(&path);

        let _listen = ex.spawn(listen);
        let recv = async || {
            rx.pop_front()
                .timeout(Duration::from_millis(20))
                .await
                .unwrap()
        };

        fn msg(body: &str) -> SealedMessage {
            Message { key: "recv", body }.sealed().unwrap()
        }

        block_on(ex.run(async {
            Timer::after(Duration::from_millis(20)).await;

            oneshot(&path, msg("hello")).await.unwrap();
            assert_eq!(recv().await, "hello".as_bytes());

            oneshot(&path, msg("there")).await.unwrap();
            assert_eq!(recv().await, "there".as_bytes());

            oneshot(&path, msg("hi")).await.unwrap();
            assert_eq!(recv().await, "hi".as_bytes());
        }));
    }
}
