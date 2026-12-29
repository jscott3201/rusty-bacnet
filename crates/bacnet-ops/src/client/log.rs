//! A log page's requests, each charged to the limits.
//!
//! One page of a Trend Log, Trend Log Multiple, Event Log or Audit Log can
//! take several requests: the log's record counts, then the ReadRange, and
//! the counts again when the log moved meanwhile. The page holds its
//! device's gate throughout, so no other request to the device goes between
//! them; the turn pays for the first request and each later one takes it
//! again ([`RequestLimits::again`]), so a page costs what it sends (#2066),
//! and requests to other devices behind the same router go in between.
//!
//! Once a Trend Log's first page is answered, [`Device::log_columns`]
//! reads what it samples, so its values can be named (#2091): one more
//! request, charged the same way, once per read rather than once per page.
//! Asking only after an answer keeps a silent device to one timeout.
//! [`Device::log_state_texts`] then reads the state texts of the binary
//! and multi-state objects whose states the columns sample (#2122): one
//! request an object, at most
//! [`MAX_STATE_TEXT_OBJECTS`](crate::format::MAX_STATE_TEXT_OBJECTS).
//! Naming never fails a read, but each says, as a [`Naming`], whether a
//! request of its timed out, so a caller that counts timeouts counts it
//! (#2131).

use std::pin::pin;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use bacnet_client::client::{BACnetClient, Station};
use bacnet_client::log_reader::{LogRequester, unsigned_value};
use bacnet_services::read_range::{ReadRangeReply, ReadRangeRequest, ReadRangeValidation};
use bacnet_transport::port::TransportPort;
use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::error::Error;
use bacnet_types::primitives::ObjectIdentifier;
use bacnet_types::sync::MutexExt;

use crate::limits::{RequestLimits, TogetherError, Turn};

#[cfg(doc)]
use crate::device::Device;

/// How a best-effort naming read ended: it never fails the read it names,
/// but a request it lost to a timeout is still a timeout (#2131).
#[must_use = "a timed-out naming request is a timeout the caller may count"]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Naming {
    /// Every request sent was answered, or refused, or none was sent.
    #[default]
    Answered,
    /// A request timed out ([`OpsError::timed_out`](crate::OpsError::timed_out)),
    /// and the naming stopped there.
    TimedOut,
}

impl Naming {
    /// Whether a request timed out.
    pub fn timed_out(self) -> bool {
        self == Self::TimedOut
    }

    pub(crate) fn of(error: &crate::OpsError) -> Self {
        if error.timed_out() {
            Self::TimedOut
        } else {
            Self::Answered
        }
    }
}

/// The requester a page reads through: requests along the device's path,
/// one after another in the page's turn.
pub(crate) struct PagedLog<'a, T: TransportPort + 'static> {
    client: &'a BACnetClient<T>,
    limits: &'a RequestLimits,
    path: Station,
    /// Taken while a request waits for it again or is out in it, and gone
    /// with a wait that failed.
    turn: Mutex<Option<Turn>>,
    /// Set until the first request, which the turn was taken for.
    first: AtomicBool,
}

impl<'a, T: TransportPort + 'static> PagedLog<'a, T> {
    /// Requests of `client` along `path`, whose device's `turn` under
    /// `limits` is the page's.
    pub(crate) fn new(
        (client, limits): (&'a BACnetClient<T>, &'a RequestLimits),
        path: Station,
        turn: Turn,
    ) -> Self {
        Self {
            client,
            limits,
            path,
            turn: Mutex::new(Some(turn)),
            first: AtomicBool::new(true),
        }
    }

    /// Send `request` in the turn, waited for again unless it is the first.
    async fn send<R>(&self, request: impl Future<Output = Result<R, Error>>) -> Result<R, Error> {
        let turn = self.turn.locked().take();
        // Gone only with an earlier request's wait, whose failure ended the
        // page: nothing goes without it.
        let mut turn = turn.ok_or(TogetherError::TimeOver)?;
        if !self.first.swap(false, Ordering::Relaxed) {
            turn = self.limits.again(turn).await?;
        }
        let answer = turn.send(pin!(request)).await;
        *self.turn.locked() = Some(turn);
        answer
    }
}

impl<T: TransportPort + 'static> LogRequester for PagedLog<'_, T> {
    async fn read_unsigned(
        &self,
        _mac: &[u8],
        log: ObjectIdentifier,
        property: PropertyIdentifier,
    ) -> Result<u64, Error> {
        let read = self.client.read_property(&self.path, log, property, None);
        let ack = self.send(read).await?;
        unsigned_value(&ack.property_value)
    }

    async fn read_range_lenient(
        &self,
        _mac: &[u8],
        request: &ReadRangeRequest,
    ) -> Result<ReadRangeReply, Error> {
        let lenient = ReadRangeValidation::Lenient;
        self.send(self.client.read_range_with(&self.path, request, lenient))
            .await
    }
}
