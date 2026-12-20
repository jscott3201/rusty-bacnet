//! The end of the low-level client's receive side, as the high-level client
//! passes it on (#3160).
//!
//! Every answer, I-Am and notification reaches the client through its
//! receive side. Once that ends without a stop (the link's receive task
//! ended after an error or a panic), sends may still go out, but nothing
//! can come back: every request then fails with
//! [`Error::ReceiveEnded`](bacnet_types::error::Error::ReceiveEnded), which
//! [`failed_locally`](super::read::failed_locally) counts as the client's
//! own failure, not a device's. A host waits for that end with
//! [`Client::receive_ended`] and opens the link again with a new client.

use std::future::Future;

use bacnet_client::client::ReceiveEnd;
use bacnet_transport::port::TransportPort;

use super::Client;

impl<T: TransportPort> Client<T> {
    /// How the low-level client's receive side ended, or `None` while it
    /// runs: [`BACnetClient::receive_end`](bacnet_client::client::BACnetClient::receive_end).
    pub fn receive_end(&self) -> Option<ReceiveEnd> {
        self.low_level().receive_end()
    }

    /// Resolves when the low-level client's receive side has ended, with how
    /// it ended:
    /// [`BACnetClient::receive_ended`](bacnet_client::client::BACnetClient::receive_ended).
    /// It owns what it waits on, so it can be spawned.
    pub fn receive_ended(&self) -> impl Future<Output = ReceiveEnd> + Send + 'static {
        self.low_level().receive_ended()
    }
}
