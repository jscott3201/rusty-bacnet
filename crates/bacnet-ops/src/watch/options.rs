//! The hub's settings: lifetimes, polling, backoffs, what a point reads,
//! and what a front end gets per change.

use std::sync::Arc;
use std::time::Duration;

use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::error::Refusal;

use super::WatchError;
use super::hub::{Lifetime, POINT_PROPERTIES};
use crate::limits::TokenBucket;

/// The default [`WatchOptions::poll_every`] and
/// [`WatchOptions::poll_floor`]: the MCP server's floor.
pub const MIN_POLL: Duration = Duration::from_secs(10);

/// The lowest [`WatchOptions::poll_floor`] a hub takes.
pub const POLL_FLOOR: Duration = Duration::from_secs(1);

/// The longest [`WatchOptions::poll_every`] a hub takes: an hour.
pub const MAX_POLL: Duration = Duration::from_secs(3600);

/// The most probes in a row [`WatchOptions::silent_after`] takes.
pub const MAX_SILENT_AFTER: u8 = 5;

/// Rows a point's snapshot holds at most: what it reads, the first read's
/// extras, and room for a device's spares.
pub const MAX_ROWS: usize = 32;

/// Samples a lease's stream holds at most.
pub const MAX_SAMPLES: usize = 1024;

/// A wait that doubles after each failure, from `first` up to `longest`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Backoff {
    /// The first wait.
    pub first: Duration,
    /// The longest wait.
    pub longest: Duration,
}

impl Backoff {
    /// A wait that never grows.
    pub const fn fixed(wait: Duration) -> Self {
        Self {
            first: wait,
            longest: wait,
        }
    }

    /// The wait after `previous` (zero for the first failure).
    pub fn next(self, previous: Duration) -> Duration {
        if previous.is_zero() {
            self.first
        } else {
            (previous * 2).clamp(self.first, self.longest)
        }
    }

    /// Refused with `refusal` unless the first wait is above 0 and at
    /// most the longest.
    fn validate(self, refusal: &'static str) -> Result<(), WatchError> {
        if self.first.is_zero() || self.longest < self.first {
            return Err(refused(refusal));
        }
        Ok(())
    }
}

/// What a watch does with a point whose device no way was ever known to: one
/// on a remote network the discovery table has held no router for since the
/// point was watched. Of a device whose way was known once the hub keeps that,
/// whichever this is, as the client forgets it ten minutes after the device's
/// last word (#3188).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissingDevice {
    /// Give the point up: [`Phase::Gone`](super::hub::Phase::Gone).
    Fail,
    /// Report it unreachable and look again after the poll backoff.
    Poll,
}

/// Which properties a poll reads one by one once the device refused RPM
/// or failed a batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fallback {
    /// Every property the point reads.
    All,
    /// The watched one only.
    Watched,
}

/// What a point reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reads {
    /// The properties an object watch reads and polls; the first is the
    /// one its state texts name.
    pub object: Vec<PropertyIdentifier>,
    /// A property watch also reads Status_Flags.
    pub property_flags: bool,
    /// Properties only the first read adds, such as Units.
    pub first: Vec<PropertyIdentifier>,
    /// The first read asks for Object_Name too, and again without it when
    /// the name may have failed the read.
    pub name: bool,
    /// A binary or multi-state object's state texts follow the first read.
    pub state_texts: bool,
    /// What a poll reads without RPM.
    pub fallback: Fallback,
}

impl Reads {
    /// The MCP server's: an object's [`POINT_PROPERTIES`], a property
    /// alone, nothing more on the first read.
    pub fn points() -> Self {
        Self {
            object: POINT_PROPERTIES.to_vec(),
            property_flags: false,
            first: Vec::new(),
            name: false,
            state_texts: false,
            fallback: Fallback::All,
        }
    }

    /// A value with its Status_Flags, named, with its Units and state
    /// texts from the first read; polled for the value alone without RPM.
    /// An object watch follows Present_Value. The TUI's watch list reads
    /// this way.
    pub fn value() -> Self {
        Self {
            object: vec![
                PropertyIdentifier::PRESENT_VALUE,
                PropertyIdentifier::STATUS_FLAGS,
            ],
            property_flags: true,
            first: vec![PropertyIdentifier::UNITS],
            name: true,
            state_texts: true,
            fallback: Fallback::Watched,
        }
    }
}

/// The hub's settings.
#[derive(Debug, Clone)]
pub struct WatchOptions {
    /// Each subscription's lifetime.
    pub lifetime: Lifetime,
    /// How long before a lifetime ends the renewal is due. It covers the wait
    /// for its turn under the client's request limits and the renewal's own
    /// request with retries
    /// (see [`renewal_margin`](super::hub::renewal_margin)). The first renewal
    /// of each subscription is due sooner, at a time of its own.
    ///
    /// A renewal whose turn doesn't come in time isn't sent, and its point is
    /// polled until it is subscribed again
    /// ([`retry_cov`](Self::retry_cov)). So a rate carries only so many
    /// subscriptions: [`RequestLimits`](crate::limits::RequestLimits) says how
    /// many.
    pub renewal_margin: Duration,
    /// The time from the start of one poll of a device to the start of the
    /// next, all its polled points read together; at least
    /// [`poll_floor`](Self::poll_floor). A poll still running when the next
    /// is due skips it. One held up by the device's other work goes as soon
    /// as it can, and the next is due this long after it starts.
    ///
    /// **While subscriptions start** a poll waits longer for its place at a
    /// rate (#3241): for about (the devices being started + the polls that
    /// wait) / (the places a second that renewals and units leave). So a host
    /// that needs its polls on time then starts its devices in steps, the next
    /// few once the last are subscribed. Measured on a simulated network, for
    /// 63 devices with 16 subscriptions each, 20 of them also polled, at ten
    /// requests a second: the longest wait was 27 s with all started at once
    /// beside units ([`together`](crate::limits::RequestLimits::together))
    /// without a pause, 11 s with 16 at a time, and 5 s so without units. After
    /// the start it was 8 s beside those units. That is no promise.
    pub poll_every: Duration,
    /// The shortest [`poll_every`](Self::poll_every) taken; at least
    /// [`POLL_FLOOR`].
    pub poll_floor: Duration,
    /// How long a silent device waits for its next probe
    /// ([`silent_after`](Self::silent_after)), as does an address at which
    /// another device answers than the one that points name there
    /// ([`Binding::Exactly`](super::Binding::Exactly)); and a point a device
    /// doesn't answer for before it is asked for alone again (#3188): by one
    /// request after a poll, or, the first time, as soon as that ends before
    /// the next poll.
    pub poll_backoff: Backoff,
    /// How many probes in a row a device must leave unanswered, each a small
    /// read of something else sent once after a request of the hub's went
    /// unanswered, before it counts as silent (#3188): 1 to
    /// [`MAX_SILENT_AFTER`]. Any answer to one shows that the device is
    /// there, and that the request or its object is at fault. A silent device
    /// is probed once after each wait of [`poll_backoff`](Self::poll_backoff),
    /// every second time with the question which instance it is.
    /// More than 1 suits a link that loses answers: each probe unanswered
    /// takes one APDU timeout more until a device that is gone is reported.
    ///
    /// These times hold for a device that answers within one APDU timeout. A
    /// slower one's probes, and its points asked alone, are sent as often as
    /// the requests of its last answered poll had to be, or as any it
    /// answered since if that is more. So each takes that many timeouts
    /// unanswered, and a slow one is found again as any other. Every fourth
    /// in a row left unanswered goes with more, for a device that got slow
    /// in its silence: a probe of a silent device with all the client's
    /// settings allow; an ask of a silent point with as many as end one
    /// timeout after the next poll is due, if the device has other points to
    /// poll or to check, and never fewer than its other requests need. So at
    /// the defaults, with 10 s between polls, a point whose object alone
    /// takes two attempts to answer is found again, and one that takes three
    /// isn't while others are polled. After a first request for several points
    /// to a device that never answered, the last probe has all the attempts the
    /// client's settings allow too.
    /// After any first read, one probe for a point the device never answered
    /// for isn't enough: it is asked which instance it is too, as that point
    /// may be all that is silent. So a device that is gone and never answered
    /// is reported one timeout later.
    ///
    /// Behind a router all that is silent there shares a quarter of the
    /// network's time, so the next probe of a device can come far later than
    /// `poll_backoff` says: at the client's default timeout and retries about
    /// 40 s later for each silent device or point there, and 96 s at the
    /// most. That is more than the default wait from the second one on; with
    /// ten it is 7 minutes, and up to 16. With a timeout of 3 s and no
    /// retries it is 12 s for each, more than that wait from the sixth on.
    pub silent_after: u8,
    /// After a subscription failed for want of an answer (rather than a
    /// refusal), a renewal failed, a check read found a subscription
    /// silent, or the device of a point that names its instance with the
    /// address named another sender, how long the point is polled before it
    /// is read and subscribed again; never sooner than
    /// [`poll_floor`](Self::poll_floor).
    /// A point found silent again, its device having sent nothing since but
    /// each subscription's first notification, waits the next wait: longer
    /// only if this backoff grows, which the default, a fixed 300 seconds,
    /// doesn't. One whose device names another sender each time waits twice as
    /// long each time, up to an hour, or up to `longest` if that is more. The
    /// first wait is next once a notification has named the instance.
    pub retry_cov: Backoff,
    /// What a point does whose device no way was ever known to.
    pub missing: MissingDevice,
    /// What a point reads.
    pub reads: Reads,
    /// Changes to one point within this window make one signal; zero for
    /// a signal per change.
    pub coalesce: Duration,
    /// Samples a lease's stream ([`Lease::samples`](super::hub::Lease::samples))
    /// holds at least before the oldest go (the channel rounds it up to a
    /// power of two).
    pub samples: usize,
    /// Points watched at once, those still cancelling included.
    pub max_points: usize,
    /// Each point is subscribed for COV where its device takes it; `false`
    /// polls every point ([`Why::PollOnly`](super::Why::PollOnly)) and
    /// sends no subscription.
    pub subscribe: bool,
    /// The most points of one device subscribed at once (#3138); `None`
    /// for no cap. The others are polled ([`Why::Capped`](super::Why::Capped)),
    /// ranked for the slots by [`PointOptions::priority`](super::PointOptions::priority)
    /// and then by which the hub was asked to watch first. A subscription
    /// the device may still hold counts until a cancel of it is answered or
    /// its lifetime has passed: one asked for with no answer, one being
    /// cancelled, one the hub stopped renewing. At least 1. An address may
    /// hold more than that where its points name an instance: see
    /// [`WatchSettings::max_subscriptions`](super::WatchSettings::max_subscriptions).
    pub max_subscriptions: Option<usize>,
    /// How often each subscribed point is read again beside its
    /// notifications (#3137), to see that its subscription still
    /// notifies; `None` for no check reads. A check read goes in the
    /// device's next poll, batched with its polled points under the same
    /// limits, so a point has at most one in a poll; after one that
    /// disagreed, the next comes no sooner than
    /// [`poll_every`](Self::poll_every) after that one came back.
    /// [`poll_every`](Self::poll_every) to [`MAX_POLL`]. See
    /// [`WatchSettings::check_every`](super::WatchSettings::check_every).
    pub check_every: Option<Duration>,
    /// The hub's own rate, taken by each request it sends but cancels;
    /// `None` for none beyond the client's limits.
    pub bucket: Option<Arc<TokenBucket>>,
    /// It serves agents (the MCP server's hub): the request-rate meter
    /// counts its requests as theirs (#2185).
    pub agent: bool,
}

impl Default for WatchOptions {
    fn default() -> Self {
        Self {
            lifetime: Lifetime::DEFAULT,
            renewal_margin: Duration::from_secs(60),
            poll_every: MIN_POLL,
            poll_floor: MIN_POLL,
            poll_backoff: Backoff {
                first: MIN_POLL,
                longest: Duration::from_secs(60),
            },
            silent_after: 1,
            retry_cov: Backoff::fixed(Duration::from_secs(300)),
            missing: MissingDevice::Poll,
            reads: Reads::points(),
            coalesce: Duration::from_secs(1),
            samples: 32,
            max_points: 256,
            subscribe: true,
            max_subscriptions: None,
            check_every: None,
            bucket: None,
            agent: false,
        }
    }
}

impl WatchOptions {
    /// Check the settings: polls no faster than the floor and at least
    /// every [`MAX_POLL`], a renewal margin inside the lifetime, backoffs
    /// that start above zero, room for one point and its rows, a cap on a
    /// device's subscriptions, if any, of at least one, and check reads, if
    /// any, no more often than polls and at least every [`MAX_POLL`].
    ///
    /// # Errors
    ///
    /// [`WatchError::Settings`], saying which setting is refused.
    pub fn validate(&self) -> Result<(), WatchError> {
        if self.poll_floor < POLL_FLOOR {
            return Err(numbered("the poll floor is at least {} s", POLL_FLOOR));
        }
        if self.poll_every < self.poll_floor {
            return Err(numbered("polls go at most every {} s", self.poll_floor));
        }
        if self.poll_every > MAX_POLL {
            return Err(numbered("polls go at least every {} s", MAX_POLL));
        }
        if self.renewal_margin.is_zero() || self.renewal_margin >= self.lifetime.duration() {
            return Err(refused("the renewal margin must be inside the lifetime"));
        }
        self.poll_backoff
            .validate("poll_backoff: the first wait must be above 0 and at most the longest")?;
        if !(1..=MAX_SILENT_AFTER).contains(&self.silent_after) {
            return Err(WatchError::Settings(
                Refusal::new("silent_after must be 1 to {}")
                    .with_value(u64::from(MAX_SILENT_AFTER)),
            ));
        }
        self.retry_cov
            .validate("retry_cov: the first wait must be above 0 and at most the longest")?;
        if self.retry_cov.first < self.poll_floor {
            return Err(refused("retry_cov waits at least the poll floor"));
        }
        if self.max_points == 0 || self.max_points > 0xFFFF {
            return Err(refused("max_points must be 1 to 65535"));
        }
        if self.max_subscriptions == Some(0) {
            return Err(refused("max_subscriptions must be at least 1"));
        }
        if let Some(every) = self.check_every {
            if every < self.poll_every {
                return Err(refused("check reads go at most every poll interval"));
            }
            if every > MAX_POLL {
                return Err(numbered("check reads go at least every {} s", MAX_POLL));
            }
        }
        if self.coalesce > Duration::from_secs(60) {
            return Err(refused("coalesce must be a minute or less"));
        }
        if !(1..=MAX_SAMPLES).contains(&self.samples) {
            return Err(WatchError::Settings(
                Refusal::new("samples must be 1 to {}").with_value(MAX_SAMPLES as u64),
            ));
        }
        let reads = &self.reads;
        if reads.object.is_empty() {
            return Err(refused("an object watch must read a property"));
        }
        // The extras: Object_Name, Status_Flags, two state texts, and
        // COV_Increment for check reads.
        let extras = 4 + usize::from(self.check_every.is_some());
        if reads.object.len() + reads.first.len() + extras > MAX_ROWS {
            return Err(WatchError::Settings(
                Refusal::new("a point reads at most {} rows").with_value(MAX_ROWS as u64),
            ));
        }
        Ok(())
    }
}

/// Settings refused for `label`.
fn refused(label: &'static str) -> WatchError {
    WatchError::Settings(Refusal::new(label))
}

/// Settings refused for `label`, whose one placeholder takes `duration`'s
/// whole seconds.
fn numbered(label: &'static str, duration: Duration) -> WatchError {
    WatchError::Settings(Refusal::new(label).with_value(duration.as_secs()))
}
