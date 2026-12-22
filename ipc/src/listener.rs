//! Listyner for ipc connections.

use ::core::{cell::RefCell, mem::DropGuard, pin::pin, time::Duration};
use ::std::{
    collections::btree_map::BTreeMap,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    rc::Rc,
};

use ::async_executor::LocalExecutor;
use ::async_net::unix::UnixListener;
use ::katalog_lib_timeout::{Timeout, TimeoutExt};

use crate::dispatcher::Dispatcher;

/// Error returned when listening stops.
#[derive(Debug, ::thiserror::Error)]
pub enum ListenError {
    /// Listener stop condition was reached.
    #[error("listener stop condition was reached")]
    StopCondition,
    /// Listener has no links on filesyste.
    #[error("listener was unlinked")]
    Unlinked,
    /// Accept failed.
    #[error("could not accept new connection\n{0}")]
    Accept(::std::io::Error),
    /// Listener could not be bound.
    #[error("could not bind unix listener\n{0}")]
    Bind(::std::io::Error),
    /// Listener file could not be opened.
    #[error("could not open listener as file\n{0}")]
    OpenFile(::std::io::Error),
    /// Listener file/path could not be moved.
    #[error("could rename listener file\n{0}")]
    Rename(::std::io::Error),
}

impl Dispatcher {
    /// Listen for connections and attach dispatcher.
    ///
    /// `stop` is ran periodically, stopping the listening if `true`.
    ///
    /// # Errors
    /// If a connection can't be accepted.
    pub async fn listen(
        self,
        listener: UnixListener,
        stop: &dyn Fn() -> bool,
    ) -> Result<!, ListenError> {
        let dispatcher = self;
        let mut counter = 0;
        let tasks = Rc::new(RefCell::new(BTreeMap::new()));
        let ex = LocalExecutor::new();
        let err = loop {
            counter += 1;
            let mut conn = pin!(listener.accept());
            let conn = loop {
                match conn.timeout_mut(Duration::from_millis(500)).await {
                    Timeout::Timeout => {
                        if stop() {
                            break Err(ListenError::StopCondition);
                        }
                    }
                    Timeout::Value(conn) => break conn.map_err(ListenError::Accept),
                }
            };

            let (stream, _addr) = match conn {
                Ok(conn) => conn,
                Err(err) => break err,
            };

            let (future, handle) = dispatcher.clone().run_channel(stream);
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

    /// Listen for connections and attach dispatcher at given path.
    ///
    /// # Errors
    /// If the listener cannot be created.
    /// Or if connections can no longer be accepted.
    pub async fn listen_at(self, path: &Path) -> Result<!, ListenError> {
        let socket_name = ::uuid::Uuid::new_v4().simple().to_string();
        let socket_path = DropGuard::new(path.with_file_name(&socket_name), |path| {
            if let Err(err) = ::std::fs::remove_file(&path)
                && !matches!(err.kind(), ::std::io::ErrorKind::NotFound)
            {
                ::log::warn!("could not remove {path:?}\n{err}");
            };
        });
        let listener = UnixListener::bind(socket_path.as_path()).map_err(ListenError::Bind)?;
        let file = ::std::fs::File::options()
            .custom_flags(::libc::O_PATH)
            .read(true) // Not used but required by api.
            .open(socket_path.as_path())
            .map_err(ListenError::OpenFile)?;
        ::std::fs::rename(socket_path.as_path(), path).map_err(ListenError::Rename)?;
        self.listen(listener, &move || match file.metadata() {
            Ok(meta) => meta.nlink() < 1,
            Err(err) => {
                ::log::warn!("could not aquire file metadata\n{err}");
                true
            }
        })
        .await
        .map_err(|err| match err {
            ListenError::StopCondition => ListenError::Unlinked,
            err => err,
        })
    }
}

#[cfg(test)]
mod tests {
    use ::core::assert_matches;

    use ::async_io::{Timer, block_on};
    use ::katalog_lib_test_help::Tempdir;
    use ::pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn create_listener() {
        let dir = Tempdir::new();
        let path = dir.join("listener.sock");
        let unix_listener = UnixListener::bind(&path).unwrap();
        let dispatcher = Dispatcher::default();
        let stop = &|| false;

        let ex = LocalExecutor::new();
        let task = ex.spawn(dispatcher.listen(unix_listener, stop));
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
        let task = ex.spawn(dispatcher.listen_at(&path));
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
        let task = ex.spawn(dispatcher.listen_at(&path));
        block_on(ex.run(async {
            Timer::after(Duration::from_millis(100)).await;
            ::std::fs::remove_file(&path).unwrap();

            match task.timeout(Duration::from_millis(500)).await {
                Timeout::Timeout => panic!("Task timed out before closing"),
                Timeout::Value(Err(err)) => assert_matches!(err, ListenError::Unlinked),
            }
        }))
    }
}
