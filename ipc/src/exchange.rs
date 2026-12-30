//! Ipc connection sending a signle message and waiting for a response.

use ::std::{path::Path, rc::Rc};

use ::async_executor::LocalExecutor;
use ::async_net::unix::UnixStream;
use ::bytes::Bytes;

use crate::{
    Message,
    channel::{self, Channel},
    error::KeySizeError,
    message::SealedMessage,
};

/// Errors encountered performing an exchange.
#[derive(Debug, ::thiserror::Error)]
pub enum ExchangeError {
    /// [UnixStream::connect] errored.
    #[error("could not connect to listener\n{0}")]
    Connect(::std::io::Error),
    /// The key of the given message was too large.
    #[error(transparent)]
    KeySize(#[from] KeySizeError),
    /// The message could not be sent.
    #[error("could not send message")]
    Send(SealedMessage),
    /// An error response was receiver.
    #[error("received an error response\n{0:#?}")]
    ErrResponse(Message<Bytes, Bytes>),
    /// No response was received before read channel was closed.
    #[error("no response was received")]
    NoResponse,
}
/// Send a single message to an ipc listener at the given path, then
/// wait for a response with the given key.
///
/// `response_key` is the key the exchange is expecting responses be sent to.
///
/// `err_response_key` is the key the exchange is expecting errors be sent to.
///
/// # Errors
/// See [ExchangeError].
pub async fn exchange(
    path: &Path,
    message: SealedMessage,
    response_key: &[u8],
    err_response_key: Option<&[u8]>,
) -> Result<Message<Bytes, Bytes>, ExchangeError> {
    let stream = UnixStream::connect(path)
        .await
        .map_err(ExchangeError::Connect)?;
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
        return Err(ExchangeError::Send(message));
    }
    _ = outgoing.kill_channel();

    let _read_incoming = ex.spawn(read_incoming);
    let _write_outgoing = ex.spawn(write_outgoing);

    ex.run(async move {
        loop {
            let Some(msg) = incoming.recv().await else {
                break Err(ExchangeError::NoResponse);
            };
            match crate::util::extract_key_message(msg.clone()) {
                Ok((key, body)) => {
                    if key == response_key {
                        break Ok(Message { key, body });
                    }
                    if let Some(err_response_key) = err_response_key
                        && key == err_response_key
                    {
                        break Err(ExchangeError::ErrResponse(Message { key, body }));
                    }
                }
                Err(err) => {
                    ::log::error!("could not extract key and body from message\n{msg:?}\n{err}")
                }
            }
        }
    })
    .await
}

#[cfg(test)]
mod tests {
    use ::core::time::Duration;

    use ::async_executor::LocalExecutor;
    use ::async_io::{Timer, block_on};
    use ::bytes::{Bytes, BytesMut};
    use ::katalog_lib_test_help::{Tempdir, init_log};
    use ::katalog_lib_timeout::TimeoutExt;

    use crate::{Dispatcher, Message, error::ExchangeError, exchange, message::SealedMessage};

    #[test]
    fn single_exchange() {
        init_log();

        let dir = Tempdir::new();
        let path = dir.join("listener.sock");
        let ex = LocalExecutor::new();

        let (listen, _) = Dispatcher::builder()
            .handler(|r| {
                r.key("recv")
                    .expects_response()
                    .handler(async move |message, tx| {
                        let Message { body, .. } = message;
                        let mut body = BytesMut::from(body);
                        body.extend_from_slice(b"-Response");
                        tx.send(
                            Message {
                                key: "response",
                                body,
                            }
                            .sealed()
                            .unwrap(),
                        )
                        .unwrap();
                    })
            })
            .finish()
            .listen_at(&path);

        let _listen = ex.spawn(listen);

        fn msg(body: &str) -> SealedMessage {
            Message { key: "recv", body }.sealed().unwrap()
        }

        let exch = async |body| {
            exchange(&path, msg(body), b"response", None)
                .timeout(Duration::from_millis(20))
                .await
                .unwrap()
        };

        block_on(ex.run(async {
            Timer::after(Duration::from_millis(20)).await;

            let response = exch("hello").await.unwrap();
            assert_eq!(response.body, "hello-Response".as_bytes());

            let response = exch("there").await.unwrap();
            assert_eq!(response.body, "there-Response".as_bytes());

            let response = exch("hi").await.unwrap();
            assert_eq!(response.body, "hi-Response".as_bytes());
        }));
    }

    #[test]
    fn exchange_delayed() {
        init_log();

        let dir = Tempdir::new();
        let path = dir.join("listener.sock");
        let ex = LocalExecutor::new();

        let (listen, _) = Dispatcher::builder()
            .handler(|r| {
                r.key("recv")
                    .expects_response()
                    .handler(async |message, tx| {
                        let Message { body, .. } = message;
                        let mut body = BytesMut::from(body);
                        body.extend_from_slice(b"-Response");
                        Timer::after(Duration::from_millis(200)).await;
                        tx.send(
                            Message {
                                key: "response",
                                body,
                            }
                            .sealed()
                            .unwrap(),
                        )
                        .unwrap();
                    })
            })
            .finish()
            .listen_at(&path);

        let _listen = ex.spawn(listen);

        fn msg(body: &str) -> SealedMessage {
            Message { key: "recv", body }.sealed().unwrap()
        }

        let exch = async |body| {
            exchange(&path, msg(body), b"response", None)
                .timeout(Duration::from_millis(250))
                .await
                .unwrap()
        };

        block_on(ex.run(async {
            Timer::after(Duration::from_millis(20)).await;

            let response = exch("hello").await.unwrap();
            assert_eq!(response.body, "hello-Response".as_bytes());

            let response = exch("there").await.unwrap();
            assert_eq!(response.body, "there-Response".as_bytes());

            let response = exch("hi").await.unwrap();
            assert_eq!(response.body, "hi-Response".as_bytes());
        }));
    }

    #[test]
    fn exchange_failure() {
        init_log();

        let dir = Tempdir::new();
        let path = dir.join("listener.sock");
        let ex = LocalExecutor::new();

        let (listen, _) = Dispatcher::builder()
            .handler(|r| {
                r.key("recv").fallible("err").handler(async |message| {
                    Err(String::from_utf8_lossy(&message.body).into_owned())
                })
            })
            .finish()
            .listen_at(&path);

        let _listen = ex.spawn(listen);

        fn msg(body: &str) -> Message<Bytes, Bytes> {
            Message { key: "recv", body }.to_bytes_message()
        }

        let exch = async |msg| {
            exchange(&path, msg, b"response", Some(b"err"))
                .timeout(Duration::from_millis(20))
                .await
                .unwrap()
        };

        block_on(ex.run(async {
            Timer::after(Duration::from_millis(20)).await;

            let response = exch(msg("hello").sealed().unwrap()).await.unwrap_err();
            let ExchangeError::ErrResponse(response) = response else {
                panic!("returend response was not `ErrResponse`\n{response:#?}");
            };
            assert_eq!(response.key, "err".as_bytes());
            assert_eq!(response.body, "hello".as_bytes());

            let response = exch(msg("there").sealed().unwrap()).await.unwrap_err();
            let ExchangeError::ErrResponse(response) = response else {
                panic!("returend response was not `ErrResponse`\n{response:#?}");
            };
            assert_eq!(response.key, "err".as_bytes());
            assert_eq!(response.body, "there".as_bytes());

            let response = exch(msg("hi").sealed().unwrap()).await.unwrap_err();
            let ExchangeError::ErrResponse(response) = response else {
                panic!("returend response was not `ErrResponse`\n{response:#?}");
            };
            assert_eq!(response.key, "err".as_bytes());
            assert_eq!(response.body, "hi".as_bytes());
        }));
    }
}
