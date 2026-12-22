//! Implementation of connection to an ipc listener.

use ::core::{pin::pin, time::Duration};
use ::std::{
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

use ::async_executor::LocalExecutor;
use ::async_io::Timer;
use ::async_net::unix::UnixStream;
use ::katalog_lib_timeout::{Timeout, TimeoutExt};

use crate::{
    channel::{self, ChannelResult},
    dispatcher::Dispatcher,
};

/// Error returned when failing to connect.
#[derive(Debug, ::thiserror::Error)]
pub enum ConnectError {
    /// A hardlink could not be created to the listener file.
    #[error("could not link listener file\n{0}")]
    Link(::std::io::Error),
    /// Socket file link could not be removed.
    #[error("could not remove socket file link\n{0}")]
    Unlink(::std::io::Error),
    /// Could not connect to socket.
    #[error("coud not connect to socket\n{0}")]
    Connect(::std::io::Error),
    /// Socket file could not be opened.
    #[error("could not open socket as file\n{0}")]
    OpenFile(::std::io::Error),
}

impl Dispatcher {
    /// Connect a channel for the given stream.
    ///
    /// Returns a pair of a future driving the channel and a handle to
    /// the message queues in use by the channel, when the handle is dropped
    /// the channel starts exiting after which the connection is closed.
    pub fn connect(self, stream: UnixStream) -> (impl Future<Output = ()>, crate::channel::Handle) {
        let (channel, handle, tx, rx) = channel::unbounded(stream);
        let dispatcher = self;

        (
            async move {
                let ex = LocalExecutor::new();
                let task = ex.spawn(async move {
                    let ChannelResult {
                        read_incoming,
                        write_outgoing,
                    } = channel.await;
                    if let Err(err) = read_incoming {
                        ::log::error!("channel reader closed with error\n{err}");
                    }
                    if let Err(err) = write_outgoing {
                        ::log::error!("channel writer closed with error\n{err}");
                    }
                });

                ex.run(async {
                    loop {
                        let Some(message) = rx.recv().await else {
                            tx.kill_channel();
                            break;
                        };

                        match dispatcher.dispatch(message).await {
                            Ok(handler) => ex.spawn(handler.handle(tx.clone())).detach(),
                            Err(err) => {
                                ::log::error!("failed to dispatch handler for message\n{err}")
                            }
                        }
                    }
                })
                .await;
                task.await;
            },
            handle,
        )
    }

    /// Connect a channel to a listener at the given path, and drive it.
    ///
    /// Every time the connection is lost three attempts will be made to connect
    /// before returning an error.
    ///
    /// # Errors
    /// If the connection cannot be established.
    pub async fn connect_to(self, path: &Path) -> Result<!, ConnectError> {
        async fn get_stream_file(
            path: &Path,
        ) -> Result<(UnixStream, ::std::fs::File), ConnectError> {
            let stream = UnixStream::connect(path)
                .await
                .map_err(ConnectError::Connect)?;
            let file = ::std::fs::File::options()
                .custom_flags(::libc::O_PATH)
                .read(true)
                .open(path)
                .map_err(ConnectError::OpenFile)?;
            Ok((stream, file))
        }

        async fn establish(path: &Path) -> Result<(UnixStream, ::std::fs::File), ConnectError> {
            let socket_name = ::uuid::Uuid::new_v4().simple().to_string();
            let socket_path = path.with_file_name(&socket_name);
            ::std::fs::hard_link(path, socket_path.as_path()).map_err(ConnectError::Link)?;
            let stream_file = get_stream_file(&socket_path).await;
            if let Err(err) = ::std::fs::remove_file(&socket_path).map_err(ConnectError::Unlink) {
                ::log::warn!("could not remove {socket_path:?}\n{err}");
            }
            stream_file
        }

        loop {
            let dispatcher = self.clone();

            let mut counter = 0;
            let (stream, file) = loop {
                counter += 1;
                match establish(path).await {
                    Ok(conn) => break conn,
                    Err(err) => {
                        if counter >= 3 {
                            return Err(err);
                        }
                    }
                }
                Timer::after(Duration::from_millis(30 * counter)).await;
            };

            let (future, handle) = dispatcher.connect(stream);
            let mut future = pin!(future);
            loop {
                match future.timeout_mut(Duration::from_mins(500)).await {
                    Timeout::Timeout => {
                        let meta = match file.metadata() {
                            Ok(meta) => meta,
                            Err(err) => {
                                ::log::warn!("could not aquire file metadata\n{err}");
                                break;
                            }
                        };
                        if meta.nlink() < 1 {
                            break;
                        }
                    }
                    Timeout::Value(..) => break,
                }
            }
            handle.kill();
        }
    }
}
