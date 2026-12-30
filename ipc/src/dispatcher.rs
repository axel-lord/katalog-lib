//! Dispatch incoming messages to handlers.

use ::core::{cell::RefCell, fmt::Debug, mem::DropGuard, time::Duration};
use ::std::{
    collections::{HashMap, btree_map::BTreeMap},
    fs::{self, File},
    io,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    rc::Rc,
};

use ::async_executor::{LocalExecutor, Task};
use ::async_io::Timer;
use ::async_net::unix::{UnixListener, UnixStream};
use ::bytes::Bytes;
use ::futures_lite::FutureExt;
use ::katalog_lib_timeout::{Timeout, TimeoutExt};
use ::katalog_lib_unsync::SharedDeque;
use ::log::trace;
use ::uuid::Uuid;

use crate::{
    Config, Sender,
    channel::{Channel, Outgoing, OutgoingSender, new_channel},
    dispatcher::{
        handler_fn::{BoundHandlerFn, HandlerFn},
        register::InitialRegister,
    },
    message::SealedMessage,
    util::{KeyExtractionError, extract_key_message},
};

mod handler_fn;
pub(crate) mod register;

/// A pair of a task and handle.
#[derive(Debug)]
struct TaskPair {
    /// Task with the given handle.
    task: Task<()>,
    /// Handle in use by task.
    handle: Option<OutgoingSender>,
}

/// A set of tasks.
#[derive(Debug, Default)]
struct TaskSet {
    /// Tasks in set.
    tasks: RefCell<BTreeMap<u64, TaskPair>>,
}

impl TaskSet {
    /// Insert a new task.
    async fn insert(&self, id: u64, task: Task<()>, handle: OutgoingSender) {
        self.tasks.borrow_mut().insert(
            id,
            TaskPair {
                task,
                handle: Some(handle),
            },
        );
    }

    /// Forward received messages to all tasks.
    async fn receive(self: Rc<Self>, rx: SharedDeque<Outgoing>) {
        loop {
            let message = rx.pop_front().await;
            for TaskPair { handle, .. } in self.tasks.borrow().values() {
                let Some(handle) = handle else {
                    continue;
                };
                _ = handle.send_raw(message.clone());
            }
        }
    }

    /// Wrap a future, removing a task from the set after it finishes.
    async fn wrap(self: Rc<Self>, id: u64, future: impl Future<Output = ()>) {
        future.await;
        self.tasks.borrow_mut().remove(&id);
    }

    /// Kill the channels of all task in set.
    async fn kill_channels(&self) {
        loop {
            let Some((_, pair)) = self.tasks.borrow_mut().pop_first() else {
                return;
            };
            let TaskPair { task, handle } = pair;
            if let Some(handle) = handle {
                handle.kill_channel();
            }

            if let Timeout::Timeout = task.timeout(Duration::from_secs(5)).await {
                ::log::error!("task await timed out after closing channel");
            };
        }
    }
}

/// Create a future which runs until the number of links to a file reaches 0.
async fn check_nlinks(file: File, pfx: &'static str, config: &Config) {
    trace!("{pfx} file checking started");
    loop {
        Timer::after(config.nlink_check_sleep).await;
        let meta = match file.metadata() {
            Ok(meta) => meta,
            Err(err) => {
                ::log::warn!("{pfx} could not aquire file metadata\n{err}");
                break;
            }
        };
        trace!("{pfx} nlink: {}", meta.nlink());
        if meta.nlink() < 1 {
            break;
        }
    }
    trace!("{pfx} file checking stopped");
}

/// Error returned when a message cannot be dispatched due to a handler for it's key not being
/// registered.
#[derive(::thiserror::Error)]
#[error("could not find dipatcher with key {key:?}")]
pub struct MissingHandlerError {
    /// Key of the missing handler.
    pub key: Bytes,
    /// Message which could not be sent.
    pub message: Bytes,
}

impl Debug for MissingHandlerError {
    fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
        f.debug_struct("MissingHandlerError")
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

/// Error returned when failing to connect.
#[derive(Debug, ::thiserror::Error)]
pub enum ConnectError {
    /// The socket could not be found.
    #[error("could not find the listener socket\n{0}")]
    NotFound(io::Error),
    /// Could not connect to socket.
    #[error("coud not connect to socket\n{0}")]
    Connect(io::Error),
    /// A hardlink could not be created to the listener file.
    #[error("could not link listener file\n{0}")]
    Link(io::Error),
    /// Socket file link could not be removed.
    #[error("could not remove socket file link\n{0}")]
    Unlink(io::Error),
    /// Socket file could not be opened.
    #[error("could not open socket as file\n{0}")]
    OpenFile(io::Error),
}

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

/// Error returned when dispatch fails.
#[derive(Debug, ::thiserror::Error)]
pub enum DispatchError {
    /// No handler could be found for the given key.
    #[error(transparent)]
    MissingDisopatcher(#[from] MissingHandlerError),
    /// The key could not be extracted.
    #[error(transparent)]
    KeyExtraction(#[from] KeyExtractionError),
}

/// Builder for a dispatcher, allows registering handlers
/// and a fallback without async code.
#[derive(Debug, Clone, Default)]
pub struct DispatcherBuilder {
    /// Handlers for dispatcher.
    handlers: HashMap<Bytes, HandlerFn>,
    /// Fallback handler, if any.
    fallback: Option<HandlerFn>,
    /// Ipc config.
    config: Rc<Config>,
    /// Welcome message sent to new connections
    /// of listener. And as first message for connections.
    welcome: Option<Bytes>,
}

impl DispatcherBuilder {
    /// Insert a handler.
    ///
    /// If no key is specified the handler is used for fallback.
    pub(crate) fn insert_handler(&mut self, key: Option<Bytes>, handler: HandlerFn) {
        if let Some(key) = key {
            self.handlers.insert(key, handler);
        } else {
            self.fallback = Some(handler);
        }
    }

    /// Add a handler to dispatcher.
    fn handler_<F>(&mut self, f: F)
    where
        F: for<'d> FnOnce(InitialRegister<'d>) -> InitialRegister<'d>,
    {
        _ = f(InitialRegister::new(self));
    }

    /// Add a handler to dispatcher.
    pub fn handler<F>(mut self, f: F) -> Self
    where
        F: for<'d> FnOnce(InitialRegister<'d>) -> InitialRegister<'d>,
    {
        self.handler_(f);
        self
    }

    /// Set config in use by dispatcher.
    pub fn config(mut self, config: impl Into<Rc<Config>>) -> Self {
        self.config.clone_from(&config.into());
        self
    }

    /// Finish building dispatcher.
    pub fn finish(self) -> Dispatcher {
        Dispatcher {
            inner: Rc::new(self),
        }
    }

    /// Set a welcome message.
    ///
    /// # Errors
    /// If the key of the message is too large.
    pub fn welcome(mut self, message: SealedMessage) -> Self {
        self.welcome = Some(message.content);
        self
    }
}

/// Dispatcher for incoming messages.
///
/// Internally the dispatcher uses reference counting, and
/// is as such cheap to clone, however this also means any
/// updates to the available handlers will be reflected in
/// all clones.
#[derive(Debug, Clone, Default)]
pub struct Dispatcher {
    /// inner state.
    inner: Rc<DispatcherBuilder>,
}

impl Dispatcher {
    /// Create a new [DispatcherBuilder].
    pub fn builder() -> DispatcherBuilder {
        DispatcherBuilder::default()
    }

    /// Create a dispatcher which accepts any message, but does noting with them.
    pub fn catch_all() -> Dispatcher {
        DispatcherBuilder::default()
            .handler(|r| r.fallback().handler(async |_| {}))
            .finish()
    }

    /// Get dispatcher config.
    pub(crate) fn config(&self) -> Rc<Config> {
        Rc::clone(&self.inner.config)
    }

    /// Returns `true` if a handler for the given key is registered,
    /// otherwise `false`.
    pub fn has_handler(&self, key: &[u8]) -> bool {
        self.inner.handlers.contains_key(key)
    }

    /// Returns `true` if the dispatcher has a fallback handler
    /// registered, otherwise `false`.
    pub fn has_fallback(&self) -> bool {
        self.inner.fallback.is_some()
    }

    /// Get handler with the given key, or fallback handler if there is no handler
    /// with the key.
    fn get_handler(
        &self,
        key: Bytes,
        message: Bytes,
    ) -> Result<(HandlerFn, Bytes), MissingHandlerError> {
        if let Some(handler) = self.inner.handlers.get(&key).cloned() {
            Ok((handler, message))
        } else if let Some(handler) = self.inner.fallback.clone() {
            Ok((handler, message))
        } else {
            Err(MissingHandlerError { key, message })
        }
    }

    /// Dispatch a [BoundHandlerFn] by reading the key and content from `message`.
    ///
    /// # Errors
    /// If the key of the message can't be extracted.
    /// Or if no dispatcher exists for the key of the message and no fallback handler is set.
    pub(crate) fn dispatch(&self, message: Bytes) -> Result<BoundHandlerFn, DispatchError> {
        let (key, message) = extract_key_message(message)?;
        let (handler, message) = self.get_handler(key.clone(), message)?;
        Ok(handler.bind(key, message))
    }

    /// Connect a channel for the given stream.
    ///
    /// Returns a pair of a future driving the channel and a handle to
    /// the message queues in use by the channel, when the handle is dropped
    /// the channel starts exiting after which the connection is closed.
    fn connect(self, stream: UnixStream) -> (impl Future<Output = ()>, OutgoingSender) {
        let Channel {
            read_incoming,
            write_outgoing,
            handle,
        } = new_channel(stream, self.config());

        let tx = handle.outgoing();
        let rx = handle.incoming();
        let sender = tx.clone();
        let (handle_r, handle_w) = (handle.clone(), handle.clone());
        let dispatcher = self;

        (
            async move {
                if let Some(welcome) = &dispatcher.inner.welcome {
                    _ = handle
                        .outgoing()
                        .send_raw(Outgoing::Message(welcome.clone()));
                }
                drop(handle);

                let ex = LocalExecutor::new();
                let read_incoming = ex.spawn(async move {
                    if let Err(err) = read_incoming.await {
                        ::log::error!("channel reader closed with error\n{err}");
                    }
                    drop(handle_r);
                });
                let write_outgoing = ex.spawn(async move {
                    if let Err(err) = write_outgoing.await {
                        ::log::error!("channel writer closed with error\n{err}");
                    }
                    drop(handle_w)
                });

                ex.run(async {
                    loop {
                        let Some(message) = rx.recv().await else {
                            trace!("messages no longer received");
                            tx.kill_channel();
                            break;
                        };

                        match dispatcher.dispatch(message) {
                            Ok(handler) => ex.spawn(handler.handle(tx.clone())).detach(),
                            Err(err) => {
                                ::log::error!("failed to dispatch handler for message\n{err}")
                            }
                        }
                    }
                    read_incoming.await;
                    write_outgoing.await;
                })
                .await;
            },
            sender,
        )
    }

    /// Connect a channel to a listener at the given path, and drive it.
    ///
    /// Every time the connection is lost three attempts will be made to connect
    /// before returning an error.
    ///
    /// # Errors
    /// If the connection cannot be established.
    pub fn connect_to(
        self,
        path: &Path,
    ) -> (impl Future<Output = Result<!, ConnectError>>, Sender) {
        async fn get_stream_file(path: &Path) -> Result<(UnixStream, File), ConnectError> {
            let stream = UnixStream::connect(path)
                .await
                .map_err(ConnectError::Connect)?;
            let file = File::options()
                .custom_flags(::libc::O_PATH)
                .read(true)
                .open(path)
                .map_err(ConnectError::OpenFile)?;
            Ok((stream, file))
        }

        async fn establish(path: &Path) -> Result<(UnixStream, File), ConnectError> {
            let socket_name = Uuid::new_v4().simple().to_string();
            let socket_path = path.with_file_name(&socket_name);
            fs::hard_link(path, socket_path.as_path()).map_err(|err| {
                if matches!(err.kind(), io::ErrorKind::NotFound) {
                    ConnectError::NotFound(err)
                } else {
                    ConnectError::Link(err)
                }
            })?;
            let stream_file = get_stream_file(&socket_path).await;
            if let Err(err) = fs::remove_file(&socket_path).map_err(ConnectError::Unlink) {
                ::log::warn!("could not remove {socket_path:?}\n{err}");
            }
            stream_file
        }

        let (tx, rx) = OutgoingSender::new();
        let dispatcher = self;

        let future = async move {
            let config = dispatcher.config();
            loop {
                let dispatcher = Dispatcher::clone(&dispatcher);

                let mut counter = 0u32;
                let (stream, file) = loop {
                    counter += 1;
                    trace!("conn attempt {counter}");
                    match establish(path).await {
                        Ok(conn) => break conn,
                        Err(err) => {
                            if counter >= config.connection_attempts {
                                return Err(err);
                            }
                        }
                    }
                    Timer::after(config.connection_attempt_delay * counter).await;
                };

                let ex = LocalExecutor::new();
                let (future, handle) = dispatcher.connect(stream);
                let tx = handle.clone();
                let rx = rx.clone();

                ex.spawn(async move {
                    loop {
                        let message = rx.pop_front().await;
                        if tx.send_raw(message).is_err() {
                            break;
                        }
                    }
                })
                .detach();

                ex.run(future.or(check_nlinks(file, "connect_to", &config)))
                    .await
            }
        };

        let tx = Sender::new(tx);

        (future, tx)
    }

    /// Internal listen function.
    async fn listen(
        self,
        listener: UnixListener,
        rx: SharedDeque<Outgoing>,
    ) -> Result<!, ListenError> {
        let _d = DropGuard::new((), |_| trace!("listener dropped"));
        let dispatcher = self;
        let mut counter = 0u64;
        let tasks: Rc<TaskSet> = Rc::default();

        let ex = LocalExecutor::new();

        let receive = ex.spawn(tasks.clone().receive(rx));

        let err = ex
            .run(async {
                loop {
                    counter += 1;
                    let conn = listener.accept().await.map_err(ListenError::Accept);

                    let (stream, _addr) = match conn {
                        Ok(conn) => conn,
                        Err(err) => break err,
                    };

                    let (future, handle) = dispatcher.clone().connect(stream);
                    let task = ex.spawn(tasks.clone().wrap(counter, future));
                    tasks.insert(counter, task, handle).await;
                }
            })
            .await;
        drop(receive);

        tasks.kill_channels().await;

        Err(err)
    }

    /// Listen for connections and attach dispatcher at given path.
    ///
    /// `rx` is a receiver for messages which will be broadcast to all active channels.
    ///
    /// # Errors
    /// If the listener cannot be created.
    /// Or if connections can no longer be accepted.
    pub fn listen_at(self, path: &Path) -> (impl Future<Output = Result<!, ListenError>>, Sender) {
        let (tx, rx) = OutgoingSender::new();
        let dispatcher = self;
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
            let config = dispatcher.config();
            dispatcher
                .listen(listener, rx)
                .or(async {
                    check_nlinks(file, "listen_at", &config).await;
                    Err(ListenError::Unlinked)
                })
                .await
        };
        let tx = Sender::new(tx);
        (future, tx)
    }

    /// Get a clone of the builder used to build this dispatcher.
    pub fn clone_builder(&self) -> DispatcherBuilder {
        (*self.inner).clone()
    }
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "serde")]
    use ::core::cell::Cell;

    use ::core::{assert_matches, iter};

    use ::async_io::block_on;
    use ::katalog_lib_test_help::{Tempdir, init_log};

    #[cfg(feature = "serde")]
    use ::pretty_assertions::assert_eq;

    #[cfg(feature = "serde")]
    use crate::Message;

    use super::*;

    #[test]
    fn connect_to_nothing() {
        init_log();

        let dir = Tempdir::new();
        let dispatcher = Dispatcher::builder()
            .config(Config {
                connection_attempts: 3, // default is 7, which takes much longer
                ..Config::new()
            })
            .finish();
        let path = dir.join("ipc.sock");

        let (conn, _) = dispatcher.connect_to(&path);

        block_on(async {
            match conn.timeout(Duration::from_millis(200)).await {
                Timeout::Timeout => panic!("connect_to timed out, should fail"),
                Timeout::Value(Err(err)) => {
                    let ConnectError::NotFound(err) = err else {
                        panic!("error should be ConnectError::NotFound, is {err:?}");
                    };

                    assert_matches!(err.kind(), ::std::io::ErrorKind::NotFound);
                }
            };
        })
    }

    #[test]
    fn create_listener_at() {
        init_log();

        let dir = Tempdir::new();
        let path = dir.join("listener.sock");

        let ex = LocalExecutor::new();
        let (listen_at, _) = Dispatcher::default().listen_at(&path);

        let listen_at = ex.spawn(listen_at);
        block_on(ex.run(async {
            match listen_at.timeout(Duration::from_millis(700)).await {
                Timeout::Timeout => {}
                Timeout::Value(Err(err)) => panic!("listener did not time out, {err}"),
            }
        }))
    }

    #[test]
    fn remove_listener() {
        init_log();

        let dir = Tempdir::new();
        let path = dir.join("listener.sock");

        let ex = LocalExecutor::new();
        let (listen_at, _) = Dispatcher::default().listen_at(&path);

        let listen_at = ex.spawn(listen_at);
        block_on(ex.run(async {
            Timer::after(Duration::from_millis(100)).await;
            ::std::fs::remove_file(&path).unwrap();

            match listen_at.timeout(Duration::from_millis(510)).await {
                Timeout::Timeout => panic!("Task timed out before closing"),
                Timeout::Value(Err(err)) => assert_matches!(err, ListenError::Unlinked),
            }
        }))
    }

    #[test]
    fn create_and_connect() {
        init_log();

        let dir = Tempdir::new();
        let path = dir.join("listener.sock");

        let ex = LocalExecutor::new();
        let (listen_at, _) = Dispatcher::default().listen_at(&path);
        let (conn, _) = Dispatcher::default().connect_to(&path);

        let listen_at = ex.spawn(listen_at.timeout(Duration::from_millis(700)));
        let conn = ex.spawn(conn.timeout(Duration::from_millis(700)));

        block_on(ex.run(async {
            let listen_at = listen_at.await;
            let conn = conn.await;
            match (listen_at, conn) {
                (Timeout::Timeout, Timeout::Timeout) => {}
                (Timeout::Value(Err(listen_at)), Timeout::Value(Err(conn))) => panic!(
                    "neither listener nor connection timed out
                    listener, {listen_at}
                    connection, {conn}"
                ),
                (Timeout::Value(Err(err)), Timeout::Timeout) => {
                    panic!("listener did not time out, {err}")
                }
                (Timeout::Timeout, Timeout::Value(Err(err))) => {
                    panic!("connection did not time out, {err}")
                }
            }
        }))
    }

    #[cfg(feature = "serde")]
    #[test]
    fn send_receive() {
        const KEY1: &str = "key-1";
        const KEY2: &str = "key-2";

        init_log();

        let dir = Tempdir::new();
        let path = dir.join("listener.sock");

        let recv_1 = Rc::new(Cell::new(false));
        let recv_2 = Rc::new(Cell::new(false));

        let ex = LocalExecutor::new();

        let recv = Rc::clone(&recv_1);
        let (listen_at, broadcast) = Dispatcher::builder()
            .handler(|r| {
                r.static_key(KEY1.as_bytes())
                    .handler(async move |message| {
                        assert_eq!(
                            message.deserialized_body::<&str>().unwrap(),
                            "Message From Connection"
                        );
                        recv.set(true);
                    })
                    .fallback()
                    .handler(async |m| panic!("unknown message {m:?}"))
            })
            .finish()
            .listen_at(&path);

        let recv = Rc::clone(&recv_2);
        let (conn, send) = Dispatcher::builder()
            .handler(|r| {
                r.static_key(KEY2.as_bytes())
                    .handler(async move |message| {
                        assert_eq!(message.deserialized_body::<u32>().unwrap(), u32::MAX / 2);
                        recv.set(true);
                    })
                    .fallback()
                    .handler(async |m| panic!("unknown message {m:?}"))
            })
            .finish()
            .connect_to(&path);

        let listen_at = ex.spawn(listen_at.timeout(Duration::from_millis(700)));
        let conn = ex.spawn(conn.timeout(Duration::from_millis(700)));

        block_on(ex.run(async {
            Timer::after(Duration::from_millis(50)).await;

            let body = &(u32::MAX / 2);
            let result = broadcast.send(
                Message {
                    key: KEY2.as_bytes(),
                    body,
                }
                .serialized()
                .unwrap(),
            );

            assert_matches!(result, Ok(..));
            let body = &String::from("Message From Connection");
            let result = send.send(
                Message {
                    key: KEY1.as_bytes(),
                    body,
                }
                .serialized()
                .unwrap(),
            );
            assert_matches!(result, Ok(..));

            assert_matches!(listen_at.await, Timeout::Timeout);
            assert_matches!(conn.await, Timeout::Timeout);
        }));

        assert_eq!((recv_1.get(), recv_2.get()), (true, true));
    }

    #[cfg(feature = "serde")]
    #[test]
    fn connect_and_disconnect() {
        init_log();

        let dir = Tempdir::new();
        let path = dir.join("listener.sock");

        let (rx, tx) = SharedDeque::pair();
        let dispatcher = Dispatcher::builder()
            .handler(|r| {
                r.static_key(b"-").handler(async move |message| {
                    tx.push_back(message.deserialized_body::<String>().unwrap());
                })
            })
            .finish();

        let ex = LocalExecutor::new();
        let (listen_at, _) = dispatcher.listen_at(&path);
        let (conn, tx) = Dispatcher::default().connect_to(&path);

        let listen_at = ex.spawn(listen_at);
        let conn = ex.spawn(conn);

        block_on(ex.run(async {
            let key = b"-";
            let body = &String::from("Hello");
            let result = tx.send(Message { key, body }.serialized().unwrap());
            assert_matches!(result, Ok(..));
            assert_eq!(rx.pop_front().await.as_str(), body.as_str());

            trace!("dropping listener");
            drop(listen_at);

            Timer::after(Duration::from_millis(600)).await;

            let result = conn.timeout(Duration::from_millis(700)).await;
            let Timeout::Value(Err(err)) = result else {
                panic!("conn timed out when it should have closed");
            };

            assert_matches!(err, ConnectError::Connect(..));
        }))
    }

    #[cfg(feature = "serde")]
    #[test]
    fn connect_and_remove() {
        init_log();

        let dir = Tempdir::new();
        let path = dir.join("listener.sock");

        let (rx, tx) = SharedDeque::pair();
        let dispatcher = Dispatcher::builder()
            .handler(|r| {
                r.static_key(b"-").handler(async move |message| {
                    tx.push_back(message.deserialized_body::<String>().unwrap());
                })
            })
            .finish();

        let ex = LocalExecutor::new();
        let (listen_at, _) = dispatcher.listen_at(&path);
        let (conn, tx) = Dispatcher::default().connect_to(&path);

        let listen_at = ex.spawn(listen_at);
        let conn = ex.spawn(conn);

        block_on(ex.run(async {
            let key = b"-";
            let body = &String::from("Hello");
            let result = tx.send(Message { key, body }.serialized().unwrap());
            assert_matches!(result, Ok(..));
            assert_eq!(rx.pop_front().await.as_str(), body.as_str());

            ::std::fs::remove_file(&path).unwrap();

            let (conn, listen_at) = ::futures_lite::future::zip(
                conn.timeout(Duration::from_millis(800)),
                listen_at.timeout(Duration::from_millis(800)),
            )
            .await;

            assert!(!::std::fs::exists(&path).unwrap());

            let Timeout::Value(Err(listen_at)) = listen_at else {
                panic!("listen_at timed out when it should have closed");
            };

            let Timeout::Value(Err(conn)) = conn else {
                panic!("conn timed out when it should have closed");
            };

            // We have to check for either as the listener may have stopped already.
            assert_matches!(conn, ConnectError::NotFound(..) | ConnectError::Connect(..));
            assert_matches!(listen_at, ListenError::Unlinked);
        }))
    }

    #[test]
    fn replace_listener() {
        init_log();

        let dir = Tempdir::new();
        let path = dir.join("listener.sock");

        let ex = LocalExecutor::new();
        let (listen_at, _) = Dispatcher::default().listen_at(&path);

        let mut listen_at = ex.spawn(listen_at);
        block_on(ex.run(async {
            assert_matches!(
                listen_at.timeout_mut(Duration::from_millis(210)).await,
                Timeout::Timeout
            );

            let (listen_at_new, _) = Dispatcher::default().listen_at(&path);

            let mut listen_at_new = ex.spawn(listen_at_new);

            assert_matches!(
                listen_at_new.timeout_mut(Duration::from_millis(210)).await,
                Timeout::Timeout
            );

            assert_matches!(
                listen_at.timeout(Duration::from_millis(50)).await,
                Timeout::Value(Err(ListenError::Unlinked))
            );
        }))
    }

    #[cfg(feature = "serde")]
    #[test]
    fn reconnect() {
        init_log();

        let dir = Tempdir::new();
        let path = dir.join("listener.sock");
        let key = b"-";

        let body = "Hello";
        let message = Message { key, body }.serialized().unwrap();

        let body_new = i32::MAX / 3;
        let message_new = Message {
            key,
            body: body_new,
        }
        .serialized()
        .unwrap();

        let (rx, tx) = SharedDeque::pair();
        let dispatcher = Dispatcher::builder()
            .handler(|r| {
                r.static_key(b"-").handler(async move |message| {
                    tx.push_back(message.deserialized_body::<String>().unwrap());
                })
            })
            .finish();

        let (rx_new, tx) = SharedDeque::pair();
        let dispatcher_new = Dispatcher::builder()
            .handler(|r| {
                r.static_key(b"-").handler(async move |message| {
                    tx.push_back(message.deserialized_body::<i32>().unwrap());
                })
            })
            .finish();

        let ex = LocalExecutor::new();
        let (listen_at, _) = dispatcher.listen_at(&path);
        let (conn, sender) = Dispatcher::default().connect_to(&path);

        let mut listen_at = ex.spawn(listen_at);
        let conn = ex.spawn(conn);

        block_on(ex.run(async {
            assert_matches!(
                listen_at.timeout_mut(Duration::from_millis(210)).await,
                Timeout::Timeout
            );

            assert_matches!(sender.send(message), Ok(..));
            assert_eq!(
                rx.pop_front()
                    .timeout(Duration::from_millis(50))
                    .await
                    .unwrap(),
                body
            );

            let (listen_at_new, _) = dispatcher_new.listen_at(&path);
            let mut listen_at_new = ex.spawn(listen_at_new);

            assert_matches!(
                listen_at_new.timeout_mut(Duration::from_millis(210)).await,
                Timeout::Timeout
            );

            assert_matches!(
                listen_at.timeout(Duration::from_millis(50)).await,
                Timeout::Value(Err(ListenError::Unlinked))
            );

            assert_matches!(sender.send(message_new), Ok(..));
            assert_eq!(
                rx_new
                    .pop_front()
                    .timeout(Duration::from_millis(50))
                    .await
                    .unwrap(),
                body_new
            );

            assert_matches!(
                conn.timeout(Duration::from_millis(210)).await,
                Timeout::Timeout
            );
        }))
    }

    #[cfg(feature = "serde")]
    #[test]
    fn with_response() {
        init_log();

        let dir = Tempdir::new();
        let path = dir.join("listener.sock");

        let (listen, _) = Dispatcher::builder()
            .handler(|r| {
                r.static_key(b"*")
                    .expects_response()
                    .handler(async |m, tx| {
                        let [a, b] = m.deserialized_body::<[u64; 2]>().unwrap();
                        _ = tx.send(
                            Message {
                                key: b"=",
                                body: &(a * b),
                            }
                            .serialized()
                            .unwrap(),
                        );
                    })
                    .static_key(b"+")
                    .expects_response()
                    .handler(async |m, tx| {
                        let [a, b] = m.deserialized_body::<[u64; 2]>().unwrap();
                        _ = tx.send(
                            Message {
                                key: b"=",
                                body: &(a + b),
                            }
                            .serialized()
                            .unwrap(),
                        )
                    })
            })
            .finish()
            .listen_at(&path);

        let (queue, rx) = SharedDeque::pair();
        let (conn, tx) = Dispatcher::builder()
            .handler(|r| {
                r.static_key(b"=").handler(async move |value| {
                    queue.push_back(value.deserialized_body::<u64>().unwrap());
                })
            })
            .finish()
            .connect_to(&path);

        let ex = LocalExecutor::new();

        let _listen = ex.spawn(listen);
        let _conn = ex.spawn(conn);

        block_on(ex.run(async {
            Timer::after(Duration::from_millis(50)).await;

            tx.send(
                Message {
                    key: b"*",
                    body: &[15, 3],
                }
                .serialized()
                .unwrap(),
            )
            .unwrap();

            assert_eq!(
                rx.pop_front().timeout(Duration::from_millis(50)).await,
                Timeout::Value(45)
            );

            tx.send(
                Message {
                    key: b"+",
                    body: &[512, 64],
                }
                .serialized()
                .unwrap(),
            )
            .unwrap();

            assert_eq!(
                rx.pop_front().timeout(Duration::from_millis(50)).await,
                Timeout::Value(576)
            );
        }))
    }

    #[cfg(feature = "serde")]
    #[test]
    fn back_and_forth() {
        init_log();

        let dir = Tempdir::new();
        let path = dir.join("listener.sock");

        let (listen, _) = Dispatcher::builder()
            .handler(|r| {
                r.static_key(b"+")
                    .expects_response()
                    .handler(async |m, tx| {
                        let [a, b] = m.deserialized_body::<[u64; 2]>().unwrap();
                        _ = tx.send(
                            Message {
                                key: b"=",
                                body: &(a + b),
                            }
                            .serialized()
                            .unwrap(),
                        )
                    })
            })
            .finish()
            .listen_at(&path);

        let (queue, rx) = SharedDeque::pair();
        let (conn, tx) = Dispatcher::builder()
            .handler(|r| {
                r.static_key(b"=")
                    .expects_response()
                    .handler(async move |value, tx| {
                        let value = value.deserialized_body::<u64>().unwrap();
                        if value < 32 {
                            _ = tx.send(
                                Message {
                                    key: b"+",
                                    body: &[value, 1],
                                }
                                .serialized()
                                .unwrap(),
                            );
                        } else {
                            queue.push_back(value);
                        }
                    })
            })
            .finish()
            .connect_to(&path);

        let ex = LocalExecutor::new();

        let _listen = ex.spawn(listen);
        let _conn = ex.spawn(conn);

        block_on(ex.run(async {
            Timer::after(Duration::from_millis(50)).await;

            tx.send(
                Message {
                    key: b"+",
                    body: &[0, 1],
                }
                .serialized()
                .unwrap(),
            )
            .unwrap();

            assert_eq!(
                rx.pop_front().timeout(Duration::from_millis(50)).await,
                Timeout::Value(32)
            );

            tx.send(
                Message {
                    key: b"+",
                    body: &[15, 3],
                }
                .serialized()
                .unwrap(),
            )
            .unwrap();

            assert_eq!(
                rx.pop_front().timeout(Duration::from_millis(50)).await,
                Timeout::Value(32)
            );

            tx.send(
                Message {
                    key: b"+",
                    body: &[512, 64],
                }
                .serialized()
                .unwrap(),
            )
            .unwrap();

            assert_eq!(
                rx.pop_front().timeout(Duration::from_millis(50)).await,
                Timeout::Value(576)
            );
        }))
    }

    #[cfg(feature = "serde")]
    #[test]
    pub fn welcome_message() {
        init_log();

        let dir = Tempdir::new();
        let path = dir.join("listener.sock");

        let (listen, _) = Dispatcher::builder()
            .welcome(
                Message {
                    key: b"hello",
                    body: "welcome",
                }
                .serialized()
                .unwrap(),
            )
            .finish()
            .listen_at(&path);

        let (tx, rx) = SharedDeque::pair();
        let (conn, _) = Dispatcher::builder()
            .handler(|r| {
                r.static_key(b"hello").handler(async move |message| {
                    tx.push_back(message.deserialized_body::<String>().unwrap());
                })
            })
            .finish()
            .connect_to(&path);

        let ex = LocalExecutor::new();
        let _listen = ex.spawn(listen);
        let _conn = ex.spawn(conn);
        block_on(ex.run(async {
            assert_eq!(
                rx.pop_front().timeout(Duration::from_millis(50)).await,
                Timeout::Value(String::from("welcome")),
            )
        }))
    }

    #[test]
    pub fn fallible_handler() {
        init_log();

        let dir = Tempdir::new();
        let path = dir.join("listener.sock");

        let (listen, _) = Dispatcher::builder()
            .handler(|r| {
                r.key("len-even")
                    .fallible("not-even")
                    .handler(async |message| {
                        if message.body.len() % 2 == 0 {
                            Ok(Message {
                                key: "is-even".into(),
                                ..message
                            }
                            .sealed()
                            .unwrap())
                        } else {
                            Err(String::from_utf8_lossy(&message.body).into_owned())
                        }
                    })
            })
            .finish()
            .listen_at(&path);

        let (tx, rx) = SharedDeque::<Result<Bytes, Bytes>>::pair();
        let err_tx = tx.clone();

        let (conn, sender) = Dispatcher::builder()
            .handler(|r| {
                r.key("is-even")
                    .handler(async move |message| tx.push_back(Ok(message.body)))
                    .key("not-even")
                    .handler(async move |message| err_tx.push_back(Err(message.body)))
            })
            .finish()
            .connect_to(&path);

        let ex = LocalExecutor::new();

        let _listen = ex.spawn(listen);
        let _conn = ex.spawn(conn);

        let recv = async || {
            rx.pop_front()
                .timeout(Duration::from_millis(20))
                .await
                .unwrap()
        };

        let send = |body: &str| {
            sender.send(
                Message {
                    key: "len-even",
                    body,
                }
                .sealed()
                .unwrap(),
            )
        };

        block_on(ex.run(async {
            send("even").unwrap();
            assert_eq!(recv().await.unwrap(), "even".as_bytes());

            send("odd").unwrap();
            assert_eq!(recv().await.unwrap_err(), "odd".as_bytes());

            send("next").unwrap();
            assert_eq!(recv().await.unwrap(), "next".as_bytes());

            send("timeout").unwrap();
            assert_eq!(recv().await.unwrap_err(), "timeout".as_bytes());

            for _ in 0..128 {
                let body: String = iter::from_fn(|| Some(::rand::random::<char>()))
                    .take(::rand::random_range(16..256))
                    .collect();

                send(&body).unwrap();
                if body.len() % 2 == 0 {
                    assert_eq!(recv().await.unwrap(), body.as_bytes());
                } else {
                    assert_eq!(recv().await.unwrap_err(), body.as_bytes());
                }
            }
        }));
    }
}
