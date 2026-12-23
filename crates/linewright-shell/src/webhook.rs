use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::extract::DefaultBodyLimit;
use axum::http::{HeaderMap, StatusCode};
use tokio::sync::Notify;
use tracing::{info, info_span, warn};

use linewright_core::address::Address;
use linewright_core::clock::Clock;
use linewright_core::domain::Timestamp;
pub use linewright_core::webhook::{
    Ci, Delivered, Delivery, Headers, Received, Receiver, Refusal, SECRET_VARIABLE, Secret,
    Unreadable,
};

use crate::listening::{Listening, bind_address};

#[derive(Clone, Debug)]
pub struct Webhooks {
    pub address: Address,
    pub secret: Secret,
}

/// Only a signed delivery's refusal says why, so a sender without the secret
/// learns nothing.
pub fn refusal_response(refusal: &Refusal) -> (StatusCode, String) {
    match refusal {
        Refusal::NoSignature | Refusal::WrongSignature => (StatusCode::UNAUTHORIZED, String::new()),
        Refusal::Unreadable(reason) => (StatusCode::BAD_REQUEST, format!("refused: {reason}\n")),
    }
}

/// The deliveries accepted since they were last taken, each with when it
/// arrived, in the order they arrived.
#[derive(Clone, Default)]
pub struct Pending(Arc<PendingDeliveries>);

#[derive(Default)]
struct PendingDeliveries {
    deliveries: Mutex<Vec<(Delivered, Timestamp)>>,
    arrived: Notify,
}

impl Pending {
    pub fn add(&self, delivered: Delivered, arrived_at: Timestamp) {
        self.0
            .deliveries
            .lock()
            .unwrap()
            .push((delivered, arrived_at));
        self.0.arrived.notify_one();
    }

    pub async fn next(&self) -> Vec<(Delivered, Timestamp)> {
        loop {
            let deliveries = self.take();
            if !deliveries.is_empty() {
                return deliveries;
            }
            self.0.arrived.notified().await;
        }
    }

    pub fn take(&self) -> Vec<(Delivered, Timestamp)> {
        std::mem::take(&mut *self.0.deliveries.lock().unwrap())
    }
}

#[derive(Clone)]
pub struct Tally {
    received: Arc<Mutex<Received>>,
    clock: Arc<dyn Clock>,
}

impl Tally {
    pub fn get(&self) -> Received {
        *self.received.lock().unwrap()
    }

    fn accepted(&self) {
        self.received.lock().unwrap().last_accepted = Some(self.clock.now());
    }

    fn refused(&self) {
        let mut received = self.received.lock().unwrap();
        received.refused += 1;
        received.last_refused = Some(self.clock.now());
    }
}

pub struct Listener {
    address: SocketAddr,
    tally: Tally,
    listening: Listening,
}

/// <https://docs.github.com/en/webhooks/webhook-events-and-payloads#payload-cap>
const PAYLOAD_CAP: usize = 25 * 1024 * 1024;

impl Listener {
    pub async fn bind(
        webhooks: &Webhooks,
        receiver: Arc<dyn Receiver>,
        pending: Pending,
        clock: Arc<dyn Clock>,
    ) -> anyhow::Result<Listener> {
        let socket = bind_address(&webhooks.address, "webhook-address").await?;
        let local = socket.local_addr()?;
        let secret = webhooks.secret.clone();
        let tally = Tally {
            received: Arc::default(),
            clock,
        };
        let router = Router::new()
            .fallback({
                let tally = tally.clone();
                move |headers, body| {
                    std::future::ready(answer(
                        &*receiver, &secret, &pending, &tally, &headers, &body,
                    ))
                }
            })
            .layer(DefaultBodyLimit::max(PAYLOAD_CAP));
        let listening = Listening::spawn(socket, router, "receiving webhook deliveries");
        info!(address = %local, "listening for webhook deliveries");
        Ok(Listener {
            address: local,
            tally,
            listening,
        })
    }

    /// The address it listens on, with the port the system chose for port 0.
    pub fn local_address(&self) -> SocketAddr {
        self.address
    }

    pub fn tally(&self) -> Tally {
        self.tally.clone()
    }

    pub async fn stop(self) {
        self.listening.stop().await;
    }
}

fn answer(
    receiver: &dyn Receiver,
    secret: &Secret,
    pending: &Pending,
    tally: &Tally,
    headers: &HeaderMap,
    body: &Bytes,
) -> (StatusCode, String) {
    let header = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
    let event = header("X-GitHub-Event");
    let span = info_span!(
        "webhook_delivery",
        event = %event.unwrap_or("none"),
        delivery = %header("X-GitHub-Delivery").unwrap_or("none"),
    );
    let _entered = span.enter();
    let read_by = Headers {
        event,
        content_type: header("Content-Type"),
        signature: header("X-Hub-Signature-256"),
    };
    match receiver.receive(secret, read_by, body) {
        Ok(Delivery::Accepted(delivered)) => {
            info!(%delivered, "accepted");
            pending.add(*delivered, tally.clock.now());
        }
        Ok(Delivery::Ignored) => info!("ignored: not a change Linewright acts on"),
        Err(refusal) => {
            warn!(reason = %refusal, "refused");
            tally.refused();
            return refusal_response(&refusal);
        }
    }
    tally.accepted();
    (StatusCode::ACCEPTED, String::new())
}
