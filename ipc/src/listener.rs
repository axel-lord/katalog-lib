//! Listyner for ipc connections.

use ::core::{cell::RefCell, mem::DropGuard, pin::pin, time::Duration};
use ::std::{
    collections::btree_map::BTreeMap,
    fs::{self, File},
    io,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    rc::Rc,
};

use ::async_executor::LocalExecutor;
use ::async_net::unix::UnixListener;
use ::katalog_lib_timeout::{Timeout, TimeoutExt};
use ::katalog_lib_unsync::SharedDeque;
use ::uuid::Uuid;

use crate::{
    channel::{self, Outgoing, OutgoingSender},
    dispatcher::Dispatcher,
};

/// Error returned when listening stops.
#[derive(Debug, ::thiserror::Error)]
pub enum ListenError {
    /// Listener has no links on filesyste.
    #[error("listener was unlinked")]
    Unlinked,
    /// Metadata for file could not be read.
    #[error("could not read listener file metadata\n{0}")]
    Metadata(io::Error),
    /// Accept failed.
    #[error("could not accept new connection\n{0}")]
    Accept(io::Error),
    /// Listener could not be bound.
    #[error("could not bind unix listener\n{0}")]
    Bind(io::Error),
    /// Listener file could not be opened.
    #[error("could not open listener as file\n{0}")]
    OpenFile(io::Error),
    /// Listener file/path could not be moved.
    #[error("could rename listener file\n{0}")]
    Rename(io::Error),
}

impl Dispatcher {
    /// Internal listen function.
    async fn listen_(
        self,
        listener: UnixListener,
        rx: SharedDeque<Outgoing>,
        file: Option<File>,
    ) -> Result<!, ListenError> {
        let dispatcher = self;
        let mut counter = 0;
        let tasks = Rc::new(RefCell::new(BTreeMap::new()));
        let ex = LocalExecutor::new();

        {
            let tasks = Rc::clone(&tasks);
            ex.spawn(async move {
                loop {
                    let message = rx.pop_front().await;
                    for (_, handle) in tasks.borrow().values() {
                        let Some(handle): &Option<channel::Handle> = handle else {
                            continue;
                        };
                        handle.send_raw(message.clone());
                    }
                }
            })
            .detach();
        }

        let err = loop {
            counter += 1;
            let mut conn = pin!(listener.accept());
            let conn = loop {
                match conn.timeout_mut(Duration::from_millis(500)).await {
                    Timeout::Timeout => {
                        if let Some(file) = &file {
                            match file.metadata() {
                                Ok(meta) => {
                                    if meta.nlink() < 1 {
                                        break Err(ListenError::Unlinked);
                                    }
                                }
                                Err(err) => {
                                    ::log::warn!("could not aquire file metadata\n{err}");
                                    break Err(ListenError::Metadata(err));
                                }
                            }
                        }
                    }
                    Timeout::Value(conn) => break conn.map_err(ListenError::Accept),
                }
            };

            let (stream, _addr) = match conn {
                Ok(conn) => conn,
                Err(err) => break err,
            };

            let (future, handle) = dispatcher.clone().connect(stream);
            let task = {
                let tasks = Rc::clone(&tasks);
                ex.spawn(async move {
                    future.await;
                    tasks.borrow_mut().remove(&counter);
                })
            };

            tasks.borrow_mut().insert(counter, (task, Some(handle)));
        };

        loop {
            let Some((_, (task, handle))) = tasks.borrow_mut().pop_last() else {
                break;
            };
            if let Some(handle) = handle {
                handle.kill();
            }
            if let Timeout::Timeout = task.timeout(Duration::from_secs(5)).await {
                ::log::error!("task await timed out after closing channel");
            };
        }

        Err(err)
    }

    /// Listen for connections and attach dispatcher.
    ///
    /// `file` if given has it's link count checked periodically, if it reaches 0 the
    /// listener is stopped.
    ///
    /// `rx` is a receiver for messages which will be broadcast to all active channels.
    ///
    /// # Errors
    /// If a connection can't be accepted.
    pub fn listen(
        self,
        listener: UnixListener,
        file: Option<File>,
    ) -> (impl Future<Output = Result<!, ListenError>>, OutgoingSender) {
        let (tx, rx) = OutgoingSender::new();
        (self.listen_(listener, rx, file), tx)
    }

    /// Listen for connections and attach dispatcher at given path.
    ///
    /// `rx` is a receiver for messages which will be broadcast to all active channels.
    ///
    /// # Errors
    /// If the listener cannot be created.
    /// Or if connections can no longer be accepted.
    pub fn listen_at(
        self,
        path: &Path,
    ) -> (impl Future<Output = Result<!, ListenError>>, OutgoingSender) {
        let (tx, rx) = OutgoingSender::new();
        let future = async move {
            let socket_name = Uuid::new_v4().simple().to_string();
            let socket_path = DropGuard::new(path.with_file_name(&socket_name), |path| {
                if let Err(err) = fs::remove_file(&path)
                    && !matches!(err.kind(), io::ErrorKind::NotFound)
                {
                    ::log::warn!("could not remove {path:?}\n{err}");
                };
            });
            let listener = UnixListener::bind(socket_path.as_path()).map_err(ListenError::Bind)?;
            let file = File::options()
                .custom_flags(::libc::O_PATH)
                .read(true) // Not used but required by api.
                .open(socket_path.as_path())
                .map_err(ListenError::OpenFile)?;
            fs::rename(socket_path.as_path(), path).map_err(ListenError::Rename)?;
            self.listen_(listener, rx, Some(file)).await
        };
        (future, tx)
    }
}

#[cfg(test)]
mod tests {
    use ::core::assert_matches;

    use ::async_io::{Timer, block_on};
    use ::katalog_lib_test_help::Tempdir;

    use super::*;

    #[test]
    fn create_listener() {
        let dir = Tempdir::new();
        let path = dir.join("listener.sock");
        let unix_listener = UnixListener::bind(&path).unwrap();
        let dispatcher = Dispatcher::default();

        let ex = LocalExecutor::new();
        let (listen, _) = dispatcher.listen(unix_listener, None);
        let task = ex.spawn(listen);
        block_on(ex.run(async {
            match task.timeout(Duration::from_millis(700)).await {
                Timeout::Timeout => {}
                Timeout::Value(Err(err)) => panic!("{err}"),
            }
        }))
    }

    #[test]
    fn create_listener_at() {
        let dir = Tempdir::new();
        let path = dir.join("listener.sock");
        let dispatcher = Dispatcher::default();

        let ex = LocalExecutor::new();
        let (listen_at, _) = dispatcher.listen_at(&path);
        let task = ex.spawn(listen_at);
        block_on(ex.run(async {
            match task.timeout(Duration::from_millis(700)).await {
                Timeout::Timeout => {}
                Timeout::Value(Err(err)) => panic!("{err}"),
            }
        }))
    }

    #[test]
    fn remove_listener() {
        let dir = Tempdir::new();
        let path = dir.join("listener.sock");
        let dispatcher = Dispatcher::default();

        let ex = LocalExecutor::new();
        let (listen_at, _) = dispatcher.listen_at(&path);
        let task = ex.spawn(listen_at);
        block_on(ex.run(async {
            Timer::after(Duration::from_millis(100)).await;
            ::std::fs::remove_file(&path).unwrap();

            match task.timeout(Duration::from_millis(510)).await {
                Timeout::Timeout => panic!("Task timed out before closing"),
                Timeout::Value(Err(err)) => assert_matches!(err, ListenError::Unlinked),
            }
        }))
    }
}
