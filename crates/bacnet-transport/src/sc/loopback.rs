use tokio::sync::{Mutex, mpsc};

use super::WebSocketPort;
use bacnet_types::error::{Error, Lifecycle};
use bytes::Bytes;

/// In-memory loopback WebSocket for unit testing.
pub struct LoopbackWebSocket {
    rx: Mutex<mpsc::Receiver<Bytes>>,
    tx: mpsc::Sender<Bytes>,
}

impl LoopbackWebSocket {
    /// Create a pair of connected loopback WebSockets.
    pub fn pair() -> (Self, Self) {
        let (tx_a, rx_b) = mpsc::channel(64);
        let (tx_b, rx_a) = mpsc::channel(64);
        (
            Self {
                rx: Mutex::new(rx_a),
                tx: tx_a,
            },
            Self {
                rx: Mutex::new(rx_b),
                tx: tx_b,
            },
        )
    }
}

impl WebSocketPort for LoopbackWebSocket {
    async fn send(&self, data: Bytes) -> Result<(), Error> {
        self.tx
            .send(data)
            .await
            .map_err(|_| Error::state(Lifecycle::Closed, "loopback ws send failed"))
    }

    async fn recv(&self) -> Result<Bytes, Error> {
        let mut rx = self.rx.lock().await;
        rx.recv().await.ok_or(Error::state(
            Lifecycle::Closed,
            "loopback ws channel closed",
        ))
    }
}
