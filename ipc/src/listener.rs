//! Listyner for ipc connections.

use ::async_executor::LocalExecutor;
use ::async_net::unix::UnixListener;

use crate::{
    channel::{self, ChannelResult, IncomingReceiver, OutgoingSender},
    dispatcher::Dispatcher,
};

/// Listener used to coordinate ipc.
#[derive(Debug, Clone)]
pub struct IpcListener {
    /// Dispatcher to use.
    dispatcher: Dispatcher,
}

/// Receive messages.
async fn recv_messages(d: &Dispatcher, tx: OutgoingSender, rx: IncomingReceiver) -> ! {
    let ex = LocalExecutor::new();
    ex.run(async {
        loop {
            let message = rx.recv().await;
            match d.dispatch(message).await {
                Ok(handler) => ex.spawn(handler.handle(&tx)).detach(),
                Err(err) => {
                    ::log::error!("failed to dispatch handler for message\n{err}");
                }
            }
        }
    })
    .await
}

impl IpcListener {
    /// Listen for connections and attach dispatcher.
    ///
    /// # Errors
    /// If a connection can't be accepted.
    pub async fn listen(self, unix_listener: UnixListener) -> Result<!, ::std::io::Error> {
        let Self { dispatcher } = self;
        let ex = LocalExecutor::new();
        let dispatcher = &dispatcher;
        ex.run(async {
            loop {
                let (stream, _addr) = unix_listener.accept().await?;
                let (channel, tx, rx) = channel::unbounded(stream);
                ex.spawn(async move {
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
                })
                .detach();
                ex.spawn(recv_messages(dispatcher, tx, rx)).detach();
            }
        })
        .await
    }
}
