//! Running an HTTP listener, the socket's or a TCP port's, until stopped.

use std::fmt;

use anyhow::Context;
use axum::Router;
use axum::serve::Listener;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::error;

pub use linewright_core::address::Address;

/// Listens on `address`, with an error naming the setting it is from.
pub async fn bind_address(address: &Address, setting: &str) -> anyhow::Result<TcpListener> {
    TcpListener::bind((address.host(), address.port()))
        .await
        .with_context(|| format!("listening on the setting `{setting}`, {address}"))
}

/// A listener being served, until [`Listening::stop`].
pub struct Listening {
    stop: CancellationToken,
    task: JoinHandle<()>,
}

impl Listening {
    /// Serves `router` on `listener`, logging what failed as `what` if
    /// serving does.
    pub fn spawn<L>(listener: L, router: Router, what: &'static str) -> Listening
    where
        L: Listener,
        L::Addr: fmt::Debug,
    {
        let stop = CancellationToken::new();
        let task = tokio::spawn({
            let stop = stop.clone();
            async move {
                let served = axum::serve(listener, router)
                    .with_graceful_shutdown(stop.cancelled_owned())
                    .await;
                if let Err(e) = served {
                    error!(error = %e, "{what} failed");
                }
            }
        });
        Listening { stop, task }
    }

    /// Stops listening, and returns once the answers being given are.
    pub async fn stop(self) {
        self.stop.cancel();
        let _ = self.task.await;
    }
}
