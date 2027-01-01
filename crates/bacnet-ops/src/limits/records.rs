//! One record per request, with the caller it was charged to (#3149).
//!
//! The low-level client makes a [`RequestRecord`] as each request it sends
//! ends ([`bacnet_client::client::outcome`]): where it went, its service
//! and invoke ID, its sizes and timings and its [`Outcome`], and nothing
//! of its service data. It makes it inside the request's own future, in
//! the caller's task, so the [`Account`] a [`charged`](super::charged)
//! call runs under is in reach there. [`caller_records`] wraps a
//! [`CallerSink`] as the sink the low-level client takes, and gives it
//! each record with that account and the time the call waited for the
//! [`RequestLimits`](super::RequestLimits); the connect builders'
//! `request_records` installs one. Off by default.
//!
//! A request the low-level client makes for itself, such as a managed COV
//! subscription's renewal, runs in no caller's task: its record says so
//! ([`Origin::is_clients_own`]) and carries no account. The watch hub's
//! polls and check reads say so too ([`Origin::WatchPoll`],
//! [`Origin::WatchCheck`], #3164), under the hub's own account; its first
//! reads and subscriptions are its account's calls. The requests one
//! call makes, such as each ReadProperty of a ReadPropertyMultiple
//! fallback or each page of a log read, each make a record under the
//! call's account.
//!
//! So does the question for the network's number
//! ([`Service::WhatIsNetworkNumber`], #3157), which a client that asks as
//! needed sends ahead of its first Who-Is, or as its `add_routed_device`
//! first needs the number: the call that sends it is charged for its
//! record. The question takes no turn of its own at the limits and is not
//! among the account's
//! [`requests`](super::Account::requests). A low-level client started with
//! another [`NetworkNumberSource`](bacnet_client::client::NetworkNumberSource)
//! never sends it by itself.
//!
//! # The limits wait
//!
//! The wait is kept per [`charged`](super::charged) call, not per request.
//! A wait taken by a call that then makes no record (it was refused before
//! it named a station) counts toward that call's next record. When one
//! call runs requests at the same time, the first record to end takes the
//! wait they all took so far, and the others what was taken since. The
//! question for the network's number waited for no turn, so its record
//! shows a wait of zero and leaves the call's to the next one: the record
//! of the Who-Is it went ahead of.
//!
//! # The sink
//!
//! The sink is called as the request ends, or where its future is
//! dropped: it must not block and must not panic. [`channel`] makes one
//! that queues the records for another task and counts those a full queue
//! dropped:
//!
//! ```
//! use std::sync::Arc;
//! use bacnet_ops::limits::records::{CallerRecord, caller_records, channel};
//!
//! let (sink, mut records) = channel::<CallerRecord>(1024);
//! let counters = sink.clone();
//! // Hand this to the low-level client's builder, or pass the sink to a
//! // connect builder's `request_records`.
//! let for_client = caller_records(Arc::new(sink));
//! # let _ = (for_client, counters.counters(), records.try_recv());
//! ```

use std::sync::Arc;
use std::time::Duration;

pub use bacnet_client::client::outcome::{
    AbortedBy, AckKind, ChannelCounters, ChannelSink, Destination, FailureCause, Origin, Outcome,
    RequestRecord, RequestSink, Service, channel,
};

use super::Account;
use super::account;

/// A request's record, with the caller it was charged to.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct CallerRecord {
    /// The low-level client's record of the request, with when it ended
    /// ([`RequestRecord::ended_at`]).
    pub request: RequestRecord,
    /// The account of the [`charged`](super::charged) call the request
    /// ran in; `None` outside one, and for a request the client made for
    /// itself.
    pub account: Option<Arc<Account>>,
    /// How long the call waited for the request limits (its account's
    /// bucket, the device's gate, the network's rate and the global rate)
    /// since its previous record: this request's wait, for a call that
    /// sends its requests one after another ([module docs](self) for a
    /// call that doesn't, and for a wait no record followed). Zero for the
    /// question for the network's number, which takes no turn at the
    /// limits. `None` without an account, where the wait is not kept. The
    /// waits inside the low-level client are [`RequestRecord::waited`].
    pub limits_waited: Option<Duration>,
}

/// Takes each request's [`CallerRecord`] as the request ends. Called from
/// the request's own future, or from its drop: keep it cheap, never block
/// in it, and it must not panic.
pub trait CallerSink: Send + Sync + 'static {
    /// One request ended as `record` says.
    fn record(&self, record: CallerRecord);
}

impl CallerSink for ChannelSink<CallerRecord> {
    fn record(&self, record: CallerRecord) {
        self.push(record);
    }
}

/// The sink the low-level client's builder takes
/// ([`ClientOptions::with_request_records`], or a builder's
/// `request_records`), which gives `sink` each record with its caller.
///
/// [`ClientOptions::with_request_records`]: bacnet_client::client::ClientOptions::with_request_records
pub fn caller_records(sink: Arc<dyn CallerSink>) -> Arc<dyn RequestSink> {
    Arc::new(WithCaller(sink))
}

struct WithCaller(Arc<dyn CallerSink>);

impl RequestSink for WithCaller {
    fn record(&self, request: RequestRecord) {
        // The client's own request runs in a task of the client's, which
        // no call charged; asked all the same, it finds no account there.
        let caller = match request.service {
            // It took no turn at the limits: what its call waited is the
            // next request's, the Who-Is it went ahead of (#3157).
            Service::WhatIsNetworkNumber => account::current().map(|own| (own, Duration::ZERO)),
            _ => account::for_record(),
        };
        let (account, limits_waited) = caller.unzip();
        self.0.record(CallerRecord {
            request,
            account,
            limits_waited,
        });
    }
}
