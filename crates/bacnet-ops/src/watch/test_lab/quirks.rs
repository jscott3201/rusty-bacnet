//! How the test lab's device and the client's link to it misbehave, as a
//! test sets it. [`link`](super::link) plays them.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::time::Duration;

use bacnet_types::enums::ErrorCode;
use bytes::Bytes;

use super::{altered, held, silent};
use crate::device::test_bus::failure::Failure;

/// How the client's link misbehaves.
#[derive(Default)]
pub(in crate::watch) struct Quirks {
    /// Nothing sent arrives, but at [`ELSEWHERE`](super::ELSEWHERE).
    pub(in crate::watch) muted: AtomicBool,
    /// No broadcast reaches the device.
    pub(in crate::watch) away: AtomicBool,
    /// The link refuses to send a ReadProperty or an RPM: nothing leaves,
    /// and the send fails, as a router's application refuses a station
    /// that names no network.
    pub(in crate::watch) unsent_reads: AtomicBool,
    /// How many sends the link refused so far, for either.
    pub(in crate::watch) unsent: AtomicUsize,
    /// The link refuses to send a SubscribeCOV or SubscribeCOVProperty, the
    /// same way: a link reconnecting as a watch starts.
    pub(in crate::watch) unsent_cov: AtomicBool,
    /// Every RPM is rejected as an unknown service.
    pub(in crate::watch) refuse_rpm: AtomicBool,
    /// Every RPM fails with an OBJECT-class error, as a device failing a
    /// whole request for one bad object.
    pub(in crate::watch) fail_rpm: AtomicBool,
    /// Every RPM with more than so many octets of service data fails so.
    pub(in crate::watch) rpm_above: Mutex<Option<(usize, Failure)>>,
    /// The next RPMs abort as too large to send.
    pub(in crate::watch) abort_rpm: AtomicU8,
    /// What the device leaves unanswered while it answers the rest (#3188).
    pub(in crate::watch) silent: Mutex<silent::Silent>,
    /// How late it answers.
    pub(in crate::watch) late: Mutex<silent::Late>,
    /// The next SubscribeCOV requests vanish, retries included.
    pub(in crate::watch) swallow_cov: AtomicU8,
    /// Every SubscribeCOV and SubscribeCOVProperty is rejected as an unknown
    /// service, as by a device without COV.
    pub(in crate::watch) refuse_cov: AtomicBool,
    /// Reject SubscribeCOVProperty alone (#3138).
    pub(in crate::watch) refuse_cov_property: AtomicBool,
    /// The next SubscribeCOV requests are refused for a full subscription
    /// table.
    pub(in crate::watch) full_cov: AtomicU8,
    /// Every SubscribeCOV's lifetime is refused as longer than the device
    /// takes (a services-class value-out-of-range error).
    pub(in crate::watch) short_lifetimes: AtomicBool,
    /// The device's answers to RPM take half a second.
    pub(in crate::watch) slow_rpm_ack: AtomicBool,
    /// How long the device takes to answer an RPM.
    pub(in crate::watch) rpm_takes: Mutex<Duration>,
    /// The device's acknowledgements of SubscribeCOV take half a second.
    pub(in crate::watch) slow_cov_ack: AtomicBool,
    /// The device's acknowledgements of SubscribeCOV come half a second
    /// late, after what it sent meanwhile: its notifications overtake them.
    pub(in crate::watch) late_cov_ack: AtomicBool,
    /// The Time_Of_Device_Restart the device answers a ReadProperty with
    /// (an Unsigned, which the hub only compares); `None` for its server's
    /// answer, which has no such property.
    pub(in crate::watch) restart_time: Mutex<Option<u8>>,
    /// When the device had a ReadProperty of that.
    pub(in crate::watch) timed: Mutex<Vec<tokio::time::Instant>>,
    /// The instance the device names itself, in place of [`LAB`](super::LAB), when its
    /// Device object is read by the wildcard instance and as the sender of
    /// its COV notifications: another device there, as far as which device
    /// answers goes.
    pub(in crate::watch) named: Mutex<Option<u32>>,
    /// The instance the device's COV notifications name as their sender,
    /// in place of [`LAB`](super::LAB) (and of `named`): a gateway naming itself.
    pub(in crate::watch) sender: Mutex<Option<u32>>,
    /// How the device fails the question which instance it is (#2833).
    pub(in crate::watch) unnamed: Mutex<super::unnamed::Unnamed>,
    /// A ReadProperty of the Device object by the wildcard instance draws
    /// an unknown-object error, as from a device without the wildcard.
    pub(in crate::watch) refuse_wildcard: AtomicBool,
    /// An RPM asking for the Device object by the wildcard instance is
    /// rejected as an unknown service, as some devices answer a request
    /// they can't take whole.
    pub(in crate::watch) reject_wildcard_rpm: AtomicBool,
    /// A ReadProperty of any Device object's Object_Identifier is answered,
    /// as by a gateway that answers for every instance.
    pub(in crate::watch) any_device: AtomicBool,
    /// A ReadProperty of another Device object's Object_Identifier is
    /// answered with the device's own, as by a device that ignores the
    /// instance asked for.
    pub(in crate::watch) self_device: AtomicBool,
    /// A ReadProperty of another Device object draws a property error, not
    /// unknown-object, as from a device that answers a missing instance
    /// with another error.
    pub(in crate::watch) deny_missing: AtomicBool,
    /// The instance a device at [`ELSEWHERE`](super::ELSEWHERE) names itself when its Device
    /// object is read by the wildcard instance, as one a device is said to
    /// have moved to; `None`, or any other request there: no answer. So does
    /// the one at [`routed_at`](super::routed_at), which refuses that
    /// otherwise.
    pub(in crate::watch) elsewhere: Mutex<Option<u32>>,
    /// How a ReadProperty of the lab device's own Device object's
    /// Object_Identifier, by its instance, is answered in place of its
    /// server: with this instance's identifier, as by a device that ignores
    /// the instance asked for, or with this error.
    pub(in crate::watch) own_device: Mutex<Option<Result<u32, ErrorCode>>>,
    /// Once `Some`, every answer to an RPM, as the link hands it to the
    /// client: where the client's buffers lie (#2944). Holding them keeps
    /// their addresses from being reused.
    pub(in crate::watch) rpm_acks: Mutex<Option<Vec<Bytes>>>,
    /// What changes every answer to an RPM on its way: a device that leaves
    /// results out, or sends them in another order (#3158).
    pub(in crate::watch) alter_rpm: Mutex<Option<altered::Alter>>,
    /// The device's UnconfirmedCOVNotifications never arrive: a broken
    /// notification path (#3137).
    pub(in crate::watch) drop_cov: AtomicBool,
    /// The device takes the next SubscribeCOV requests, but its answers are
    /// lost (#3138).
    pub(in crate::watch) lose_cov_ack: AtomicU8,
    /// The subscriptions the device took and holds (#3138).
    pub(in crate::watch) held: Mutex<held::Held>,
    /// Once above zero, the most confirmed requests the lab takes, those the
    /// link refused included: the next panics the task sending it. A hub
    /// sending without end keeps the paused clock from moving, so a test's
    /// bounded waits never fire; this stops it, and they do.
    pub(in crate::watch) budget: AtomicUsize,
    /// Something for the device comes: a request, or a test's own call. One
    /// at rest ([`Lab::rest`](super::Lab::rest)) wakes for it.
    pub(in crate::watch) called: tokio::sync::Notify,
}

impl Quirks {
    /// The `count`th request was tried: panics past the
    /// [`budget`](Self::budget).
    pub(super) fn tried(&self, count: usize) {
        let budget = self.budget.load(Ordering::Relaxed);
        assert!(
            budget == 0 || count <= budget,
            "{budget} requests, {} of them refused by the link: the hub sends without end",
            self.unsent.load(Ordering::Relaxed)
        );
    }
}

/// Whether `counter` was above zero, taking one off it.
pub(super) fn take(counter: &AtomicU8) -> bool {
    counter
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1))
        .is_ok()
}
