//! The requests a device's scheduler runs as jobs, one at a time: starting
//! a point (a first read, then a managed COV subscription), cancelling
//! one, polling a batch, and asking where a device that stopped answering
//! went. Every one goes to the point's address: a local station at its
//! MAC, a routed one through the router its row in the discovery table
//! names; none looks the device up by its instance. A start and a poll
//! also say what instance the table names at the address once answered,
//! and a verify reads only that, sending nothing (#2603).
//!
//! Every request takes its turn at the device's gate in the client's
//! limits, so the hub, the browser and the writes never have more than one
//! confirmed request outstanding to a device between them. The managed
//! subscription's renewals, sent by its own task once per lifetime, take
//! the same gate, though no rate slot. No lock is held across an await.

use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use tokio::time::Instant;

use bacnet_client::client::outcome::Origin;
use bacnet_client::client::{
    CovPropertySubscription, ManagedCovSubscription, ManagedCovSubscriptionOptions, Station,
};
use bacnet_transport::port::TransportPort;
use bacnet_types::enums::{ErrorCode, ObjectType, PropertyIdentifier};
use bacnet_types::error::{Error, RemoteError};
use bacnet_types::primitives::ObjectIdentifier;
use bytes::Bytes;

use super::hub::Inner;
use super::hub::first::first_read;
use super::options::{Fallback, Reads, WatchOptions};
use super::shared::{Shared, by_increment, take_increment};
use super::support::{CovSupport, NameAnswer, fills_table, refuses_service};
use super::{Binding, Point, Watched, asks};
use crate::client::batch::isolate::{self, Ask, Found, Isolated, Probes, Way};
use crate::client::batch::{Asked, BatchRow, Cut, Missing, Riders};
use crate::client::tries::Attempts;
use crate::client::{device_error, failed_locally, unreachable};
pub(super) use crate::device::Answer;
use crate::device::confirm::{left_silence, named, silence, unnamed};
use crate::device::{DeviceAddress, Settled, path_to};
use crate::format::{PropertyError, RawRow};
use crate::reading::owned_octets;

/// How long a cancel waits, twice over: this long at most for its device's
/// turn, and then, once it has that, this long at most for its answer. The
/// two are kept apart, up to a minute in all, because they end apart
/// ([`CancelEnd`]): without a turn nothing was sent, and the device isn't
/// silent.
const CANCEL_WAIT: Duration = Duration::from_secs(30);

/// How a point's start went.
pub(super) struct Started {
    /// Where the device is; `None` when no route to its address is known,
    /// and then nothing was sent.
    pub(super) target: Option<Station>,
    /// The instance at the address as the start began: what the device
    /// last named itself to the client, else the discovery table's row,
    /// else one read by the wildcard instance once the first read was
    /// answered (#2603).
    pub(super) before: Option<u32>,
    /// `before` is the device's own word, not the table's.
    pub(super) vouched: bool,
    /// The instance the discovery table, or a read by the wildcard
    /// instance, names at the address once the start is answered, if
    /// either does: not what it named when the start began, which a
    /// device taking the address meanwhile can change.
    pub(super) instance: Option<u32>,
    /// The first read, unless no route is known.
    pub(super) first: Option<Result<Vec<RawRow>, Error>>,
    /// When the first read ended, for its sample.
    pub(super) read_at: Option<(Instant, SystemTime)>,
    /// The object's COV_Increment as the first read had it, if it was read
    /// for the checks ([`take_increment`]).
    pub(super) increment: Option<f64>,
    /// The subscription, or why there is none.
    pub(super) outcome: Outcome,
    /// What is known of the point's COV now.
    pub(super) cov: CovSupport,
    /// A following point's device was asked which it is before anything
    /// was read, and nothing more was sent (#2795).
    pub(super) skipped: Option<Skipped>,
    /// What was found once the first read went unanswered (#3188); `None`
    /// when it was answered, or nothing more could be sent.
    pub(super) found: Option<Found<u32>>,
    /// What came of asking the device which instance it is, if that was
    /// asked.
    pub(super) naming: Option<NameAnswer>,
}

impl Started {
    /// A start that read nothing and asked for no subscription, of the
    /// device `before` names, by its own word if `vouched`.
    fn nothing(before: Option<u32>, vouched: bool, cov: CovSupport) -> Self {
        Self {
            target: None,
            before,
            vouched,
            instance: before,
            first: None,
            read_at: None,
            increment: None,
            outcome: Outcome::NotAsked,
            cov,
            skipped: None,
            found: None,
            naming: None,
        }
    }
}

/// What a start may ask of its device beside its own requests.
pub(super) struct Asking {
    /// How often the first read is sent at most.
    pub(super) attempts: Attempts,
    /// The point may take one of the device's capped subscriptions.
    pub(super) slot: bool,
    /// The device may be asked which instance it is, no answer or table
    /// naming one: that isn't left out of its starts.
    pub(super) name: bool,
    /// Its last answer to that was no name.
    pub(super) unsaid: bool,
    /// What tells whether the device is there, should the first read go
    /// unanswered.
    pub(super) probes: Probes<u32>,
    /// The properties of the point known never to answer: not read.
    pub(super) mute: Vec<Asked>,
}

/// Why nothing of a point's start was taken (#2795): a following one's, but
/// for the first of these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Skipped {
    /// The device at the address named another instance (`before`).
    Elsewhere,
    /// The device there didn't name itself to the read that asks it: nothing
    /// there confirms it.
    Unconfirmed,
    /// Two or more addresses claiming the instance may be the device, its
    /// place settled as a handle's first placement is (#2824).
    Ambiguous,
    /// The Who-Is for the instance, sent before its place is first watched
    /// (#2824), couldn't be sent: nothing confirmed the place.
    Unsent,
    /// The discovery table was full once that Who-Is settled, with no row
    /// left for an answer to it: the device's own claim may have been
    /// dropped (#2824).
    TableFull,
}

/// Whether a start asked for its subscription, and how that went.
pub(super) enum Outcome {
    /// Not asked: the first read had no answer, or no route is known.
    NotAsked,
    /// Not asked: the device refused the service itself before.
    Refused,
    /// Not asked: the hub's settings poll every point.
    PollOnly,
    /// Not asked: the device's subscriptions are capped, and points ranked
    /// ahead of this one hold them (#3138).
    Capped,
    /// Asked: the subscription, or the device's refusal or silence.
    Asked(Result<ManagedCovSubscription, Error>),
}

/// The properties `point` reads, each with its element: for a poll, and
/// with the first read's extras.
pub(super) fn wanted(reads: &Reads, point: &Point) -> Vec<Asked> {
    match point.watched {
        Watched::Object => reads.object.iter().map(|p| (*p, None)).collect(),
        Watched::Property { property, index } => {
            let mut wanted = vec![(property, index)];
            if reads.property_flags && property != PropertyIdentifier::STATUS_FLAGS {
                wanted.push((PropertyIdentifier::STATUS_FLAGS, None));
            }
            wanted
        }
    }
}

/// `point` as a row of a poll, its requests recorded as made by `origin`
/// when every row they read names it ([`BatchRow::origin`]).
pub(super) fn poll_row(
    reads: &Reads,
    process: u32,
    point: &Point,
    origin: Option<Origin>,
) -> BatchRow<u32> {
    let wanted = wanted(reads, point);
    let one_by_one = match reads.fallback {
        Fallback::All => wanted.len(),
        Fallback::Watched => 1,
    };
    BatchRow {
        key: process,
        object: point.object,
        wanted,
        one_by_one,
        origin,
        cut: Cut::No,
    }
}

/// Note where `shared`'s device is, read the point once, and subscribe
/// unless the read had no answer, the device refused the service before,
/// or the point may not take one of the device's capped subscriptions
/// ([`Asking::slot`]). A first read left unanswered is followed by the
/// probes, and, the device there, by the point asked alone
/// ([`asks::rescue`], #3188).
/// When neither the discovery table nor an earlier read knows the instance
/// at the address, it is read once by the wildcard instance after the
/// first read is answered, and remembered for the address (#2603). A
/// following point's place, unless confirmed already, is settled first as
/// a handle's first placement is, one Who-Is for the instance before its
/// claims are asked (#2824): two or more that may be the device give the
/// point up as unconfirmed, nothing read or subscribed.
pub(super) async fn start<T: TransportPort + 'static>(
    inner: Arc<Inner<T>>,
    shared: Arc<Shared>,
    address: DeviceAddress,
    asking: Asking,
) -> Started {
    let point = &shared.point;
    // The service its subscription sends, which the client's memory of
    // the device's COV services is kept by.
    let sends = &shared.sends();
    let address = &address;
    let client = &inner.client;
    if let Binding::Follows { instance, network } = point.device {
        let key = client.key(network, instance);
        let skipped = match client.settle_place(key, address).await {
            Settled::Ambiguous => Some(Skipped::Ambiguous),
            Settled::Unsent => Some(Skipped::Unsent),
            Settled::TableFull => Some(Skipped::TableFull),
            Settled::Here | Settled::Open => None,
        };
        if skipped.is_some() {
            return Started {
                instance: Some(instance),
                skipped,
                ..Started::nothing(None, false, client.cov_known(address, sends))
            };
        }
    }
    let said = client.said(address);
    let before = match said {
        Some(said) => Some(said),
        None => client.instance_at(address).await,
    };
    // The point's device from here, so a notification overtaking this
    // start is checked against what the device last said of itself.
    shared.learn(before, said.is_some());
    let known = client.cov_known(address, sends);
    let target = path_to(client.low_level(), address).await;
    // No route: nothing is sent, and the point waits for one.
    let Ok(target) = target else {
        return Started::nothing(before, said.is_some(), known);
    };
    // Before anything is sent: the device may notify as soon as it takes
    // the subscription, before this job is back with the scheduler, and
    // the receiver only takes notifications from where the device is.
    shared.lock().target = Some(target.clone());
    let wanted = First::of(&inner.options, point, shared.increment, asking.mute);
    let tries = &asking.probes.tries;
    let mut found = None;
    let mut whole = false;
    let read = async {
        let read = read(&inner, point.object, &wanted, address, before).await;
        read.map_err(|(error, all)| {
            whole = all;
            error
        })
    };
    let mut first = match tries.send(asking.attempts, read).await {
        Ok(rows) => Ok(rows),
        Err(error) if unreachable(&error) => {
            let (point, failed) = ((&*shared, address), (error, whole));
            match asks::rescue(&inner, point, &wanted, failed, &asking.probes).await {
                Ok(rescued) => {
                    found = Some(rescued.found);
                    rescued.first
                }
                Err(error) => Err(error),
            }
        }
        Err(error) => Err(error),
    };
    let increment = match &mut first {
        Ok(rows) => wanted.complete(rows),
        Err(_) => None,
    };
    let read_at = Some((Instant::now(), SystemTime::now()));
    // One of the probes may have asked which device this is: its answer is
    // the start's own, and the question doesn't go again.
    let probed = found.as_ref().and_then(asks::named_by);
    let told = probed.and_then(NameAnswer::instance);
    let said = told.or(said);
    let before = said.or(before);
    // The point's device, from what answered at its address, unless an
    // answer named it already or the device refused that read before. A
    // following point's device is its own instance (#2795): the table's row
    // names nothing of the device there, so it is asked, once an address,
    // unless it named itself to the client already.
    let marked = client.wildcard_refused(address);
    let unknown = shared.confirmed().is_none() && !marked;
    let follows = point.device.instance();
    let ask = before.is_none() || (follows.is_some() && said.is_none());
    let unread = first.as_ref().is_err_and(unreachable);
    // An error is an answer too, and a following point's subscription would
    // go next.
    let unsent = first.as_ref().is_err_and(failed_locally);
    let answered = first.is_ok() || (follows.is_some() && !unread && !unsent);
    let unsaid = asking.unsaid || marked || probed.is_some();
    let mut nameless = follows.is_some() && said.is_none() && unsaid;
    let mut naming = None;
    let (before, vouched) = match before {
        // It didn't name itself, now or before, and is asked again later.
        _ if ask && unknown && answered && (probed.is_some() || !asking.name) => (None, true),
        _ if ask && unknown && answered => {
            let asked = NameAnswer::from(&client.ask_instance(address).await);
            nameless = match asked {
                NameAnswer::Named(_) => false,
                NameAnswer::Refused | NameAnswer::Unsaid => true,
                // No answer: the last one stands.
                NameAnswer::Silent | NameAnswer::Unasked => nameless,
            };
            naming = Some(asked);
            (asked.instance(), true)
        }
        known => (known, said.is_some()),
    };
    // Nothing of the start is the point's, and nothing more is asked of the
    // device, when the device there named another instance than a following
    // point's, or than an answer named for a pinned one. For that one only
    // what this start was told counts: a name the client remembers may be of
    // a device that was there for a moment, and the point goes on until the
    // hub has asked. Nor, for a following point, when the device's last answer
    // to that was no name ([`naming`](super::device::naming)): a read of the
    // instance's own Device object names nothing, and no address the device
    // left was asked. The first read's values are dropped.
    let confirmed = || shared.confirmed().filter(|_| told.is_some());
    let skipped = match follows.or_else(confirmed) {
        Some(own) if vouched && before.is_some_and(|found| found != own) => {
            Some(Skipped::Elsewhere)
        }
        Some(_) if nameless && !unread => Some(Skipped::Unconfirmed),
        _ => None,
    };
    if skipped.is_some() {
        return Started {
            target: Some(target),
            skipped,
            found,
            naming,
            ..Started::nothing(before, vouched, known)
        };
    }
    let (outcome, observed, cov) = if first.as_ref().is_err_and(unreachable) {
        // Subscribing would only time out too.
        (Outcome::NotAsked, None, known)
    } else if !inner.options.subscribe {
        (Outcome::PollOnly, None, known)
    } else if known == CovSupport::Refused {
        (Outcome::Refused, None, CovSupport::Refused)
    } else if !asking.slot {
        (Outcome::Capped, None, known)
    } else {
        let subscribe = subscribe(&inner, (target.clone(), address), &shared);
        let outcome = tries.send(Attempts::Budget, subscribe).await;
        let (observed, cov) = match &outcome {
            Ok(_) => (Some(true), CovSupport::Accepted),
            // Not the device's last word: it is asked again. A request
            // the client itself failed (a link reconnecting, say) is no
            // word of the device's at all.
            Err(error) if unreachable(error) || failed_locally(error) || fills_table(error) => {
                (None, known)
            }
            Err(error) => (refuses_service(error).then_some(false), CovSupport::Refused),
        };
        (Outcome::Asked(outcome), observed, cov)
    };
    // What the table names at the address now, once the start is answered.
    let instance = client.instance_at(address).await;
    // Kept for the address, unless another device may have answered.
    if let Some(accepted) = observed
        && (before.is_none() || instance.is_none() || before == instance)
    {
        client.cov_observed(address, sends, accepted, before.or(instance));
    }
    Started {
        target: Some(target),
        before,
        vouched,
        instance,
        first: Some(first),
        read_at,
        increment,
        outcome,
        cov,
        skipped: None,
        found,
        naming,
    }
}

/// What a point's first read asks for.
pub(super) struct First {
    /// The properties, the watched one first.
    wanted: Vec<Asked>,
    /// Object_Name is asked for too.
    name: bool,
    /// One ReadProperty of the watched property is all it is: a watch of
    /// one property alone, or of an array element.
    single: bool,
    /// The object's COV_Increment is among them for the checks, which weigh
    /// a change by it, unless the point carries its own (#3137).
    increment: bool,
    /// For the checks alone: kept out of the rows.
    hidden: bool,
    /// Properties not asked for: they never answer, and have no value.
    mute: Vec<Asked>,
}

impl First {
    /// For `point`, subscribed with `increment` of its own if any, `mute`
    /// its properties that never answer.
    fn of(options: &WatchOptions, point: &Point, increment: Option<f32>, mute: Vec<Asked>) -> Self {
        let reads = &options.reads;
        let mut wanted = wanted(reads, point);
        let increment = options.check_every.is_some() && increment.is_none() && by_increment(point);
        let alone = wanted.len() == 1 && reads.first.is_empty() && !reads.name && !increment;
        let mut first = Self {
            single: matches!(point.watched, Watched::Property { index, .. } if alone || index.is_some()),
            wanted: Vec::new(),
            name: false,
            increment: false,
            hidden: false,
            mute: Vec::new(),
        };
        if first.single {
            wanted.truncate(1);
        } else {
            wanted.extend(reads.first.iter().map(|p| (*p, None)));
            let cov_increment = PropertyIdentifier::COV_INCREMENT;
            first.increment = increment;
            first.hidden = increment && !wanted.iter().any(|(p, _)| *p == cov_increment);
            if first.hidden {
                wanted.push((cov_increment, None));
            }
            first.name = reads.name;
            wanted.retain(|asked| !mute.contains(asked));
            first.mute = mute;
        }
        first.wanted = wanted;
        first
    }

    /// The properties, without Object_Name.
    pub(super) fn properties(&self) -> Vec<PropertyIdentifier> {
        self.wanted.iter().map(|(p, _)| *p).collect()
    }

    /// The read as a row of its own, for the point of `process` on `object`.
    pub(super) fn row(&self, process: u32, object: ObjectIdentifier) -> BatchRow<u32> {
        let mut wanted = self.wanted.clone();
        let name = (PropertyIdentifier::OBJECT_NAME, None);
        if self.name && !wanted.contains(&name) {
            wanted.push(name);
        }
        BatchRow {
            key: process,
            object,
            one_by_one: wanted.len(),
            wanted,
            origin: None,
            cut: Cut::No,
        }
    }

    /// What the point keeps of `rows`, as answered: a property the answer
    /// left out has no value, as a point started again must not show the
    /// one it had before as just read (#3158). The object's COV_Increment,
    /// if it was read for the checks.
    fn complete(&self, rows: &mut Vec<RawRow>) -> Option<f64> {
        for (property, _) in self.wanted.iter().chain(&self.mute) {
            if !rows.iter().any(|(p, _)| p == property) {
                rows.push((*property, Err(PropertyError::NoValue)));
            }
        }
        match self.increment {
            true => take_increment(rows, self.hidden),
            false => None,
        }
    }
}

/// The first read of `object`, as `first` has it: one ReadProperty when
/// that is all it is, a property the device can't give being an error row;
/// and otherwise through [`first_read`] with the hub's [`Reads`]. One larger
/// than the device is known to take goes property by property.
///
/// # Errors
///
/// The device's silence, or the client's or the link's own failure, and
/// whether the request asked for all of `first` at once.
async fn read<T: TransportPort + 'static>(
    inner: &Inner<T>,
    object: ObjectIdentifier,
    first: &First,
    address: &DeviceAddress,
    instance: Option<u32>,
) -> Result<Vec<RawRow>, (Error, bool)> {
    let client = &inner.client;
    let reads = &inner.options.reads;
    let mut reader = client.reader(address, instance);
    if first.single {
        let (property, index) = first.wanted[0];
        // The client's readers are never stopped by their flag.
        return match reader
            .rp(object, property, index)
            .await
            .map_err(device_error)
        {
            // The client's own buffer, of this value alone: kept as it is.
            Ok(data) => Ok(vec![(property, Ok(Bytes::from(data)))]),
            // A request never sent fails the first read as it does for a
            // whole object's (`Reader::properties`, #2610), not as a row.
            Err(error) if unreachable(&error) || failed_locally(&error) => Err((error, false)),
            Err(error) => Ok(vec![(property, Err(PropertyError::from(error)))]),
        };
    }
    let fits = first.wanted.len() <= client.batch_room(address).row;
    reader.rpm &= fits;
    let properties = first.properties();
    let read = first_read(
        &mut reader,
        object,
        &properties,
        reads.name,
        reads.state_texts,
    )
    .await;
    if fits {
        client.settle(&reader);
    }
    // The hub keeps these rows past the read: an RPM answer's values are
    // copied out of it, a ReadProperty value keeps its own buffer.
    read.map(kept)
        .map_err(|halt| (device_error(halt), reader.rpm))
}

/// `rows` with each value in a buffer of its own, for the hub to keep
/// ([`owned_octets`]): a ReadPropertyMultiple value is a slice of that whole
/// answer, which a point's snapshot and its samples would otherwise keep
/// alive for as long as they hold the value, so it is copied out at its own
/// size; a ReadProperty value already holds the client's buffer alone and
/// is kept as it is.
pub(super) fn kept(rows: Vec<RawRow>) -> Vec<RawRow> {
    rows.into_iter()
        .map(|(property, value)| (property, value.map(|raw| Bytes::from(owned_octets(raw)))))
        .collect()
}

/// Ask for the managed subscription: SubscribeCOV for an object,
/// SubscribeCOVProperty for one property, or for an object's Present_Value
/// with the point's own increment ([`Shared::sends`]), unconfirmed and
/// finite.
async fn subscribe<T: TransportPort + 'static>(
    inner: &Inner<T>,
    (target, address): (Station, &DeviceAddress),
    shared: &Shared,
) -> Result<ManagedCovSubscription, Error> {
    let (process, point) = (shared.process, &shared.point);
    let options = &inner.options;
    let client = inner.client.low_level();
    let limits = inner.client.limits();
    let managed = ManagedCovSubscriptionOptions::default()
        .with_renewal_margin(options.renewal_margin)
        .with_renewal_gate(limits.gate(address));
    // The first request goes under this turn; renewals take the gate
    // themselves.
    let _turn = limits.turn(address).await?;
    match shared.sends() {
        Watched::Object => {
            Arc::clone(client)
                .manage_cov_subscription(
                    &target,
                    process,
                    point.object,
                    false,
                    options.lifetime.secs(),
                    managed,
                )
                .await
        }
        Watched::Property { property, index } => {
            let subscription = CovPropertySubscription {
                subscriber_process_identifier: process,
                monitored_object_identifier: point.object,
                monitored_property_identifier: property,
                monitored_property_array_index: index,
                confirmed: false,
                lifetime: options.lifetime.0,
                cov_increment: shared.increment,
            };
            Arc::clone(client)
                .manage_cov_property_subscription(&target, subscription, managed)
                .await
        }
    }
}

/// One poll of a device's rows.
#[derive(Debug)]
pub(super) struct Polled {
    /// The rows read, in the order asked for: each its properties as read,
    /// one the device's answer left out having no value, or missing from
    /// the answer altogether.
    pub(super) rows: Vec<(u32, Result<Vec<RawRow>, Missing>)>,
    /// Why the rows in `unread` weren't read: the device stopped answering,
    /// or it couldn't be reached at all (no row for it, or no route).
    pub(super) stopped: Option<Error>,
    /// The rows not read for that, one read only in part included; empty
    /// when every row was, or `found` names it.
    pub(super) unread: Vec<u32>,
    /// What was found of a request the device left unanswered (#3188).
    pub(super) found: Option<Found<u32>>,
    /// The rows of each ReadPropertyMultiple the device answered.
    pub(super) together: Vec<Vec<u32>>,
    /// The instance the device named in the same ReadPropertyMultiple, its
    /// Device object read by the wildcard instance: the poll's answer is
    /// that device's. `None` without RPM, or when it gave none.
    pub(super) answered: Option<u32>,
    /// What it answered that in place of its name, if it did (#2833).
    pub(super) unnamed: Option<NameAnswer>,
    /// The instance the discovery table, or a read by the wildcard
    /// instance, names at the address once the poll is answered.
    pub(super) table: Option<u32>,
}

/// The key of a poll's row, or a probe, that reads the Device object by the
/// wildcard instance: no subscriber process identifier is this one.
pub(super) const IDENTITY_ROW: u32 = u32::MAX;

/// A device's poll as its scheduler asks for it.
pub(super) struct Poll {
    pub(super) rows: Vec<BatchRow<u32>>,
    /// The device may be asked in it which instance it is.
    pub(super) name: bool,
    /// What tells whether the device is there, should a request go
    /// unanswered.
    pub(super) probes: Probes<u32>,
}

/// The row asking the device which instance it is, by the wildcard
/// instance, in a ReadPropertyMultiple: it rides with the first batch,
/// costs no request of its own, and none is sent for it without RPM.
fn identity_row() -> BatchRow<u32> {
    let Ask {
        key,
        object,
        property,
    } = identity_ask();
    BatchRow {
        key,
        object,
        wanted: vec![property],
        one_by_one: 0,
        origin: None,
        cut: Cut::No,
    }
}

/// The same question as one ReadProperty: a probe (#3188).
pub(super) fn identity_ask() -> Ask<u32> {
    Ask {
        key: IDENTITY_ROW,
        object: ObjectIdentifier::new(ObjectType::DEVICE, ObjectIdentifier::WILDCARD_INSTANCE)
            .expect("the wildcard instance is a valid instance"),
        property: (PropertyIdentifier::OBJECT_IDENTIFIER, None),
    }
}

impl Polled {
    /// The device stopped answering, no probe answered either, or no way to
    /// it is known any more: the poll gave up on the rows left.
    pub(super) fn unreachable(&self) -> bool {
        let gone =
            |error: &Error| unreachable(error) || matches!(error, Error::UnknownDevice { .. });
        self.stopped.as_ref().is_some_and(gone)
    }
}

/// Poll the device at `address` as `poll` says, its rows together, by RPM
/// unless it refused it, asking in the same request which instance the
/// device is (#2603), unless it refused that within the hour. The
/// batches are of a size the device takes, as far as the client knows, and
/// a request it leaves unanswered is looked into ([`isolate`], #3188).
pub(super) async fn poll<T: TransportPort + 'static>(
    inner: Arc<Inner<T>>,
    address: DeviceAddress,
    poll: Poll,
) -> Polled {
    let client = &inner.client;
    let rpm = !client.refused_rpm(&address);
    let ask = rpm && poll.name && !client.wildcard_refused(&address);
    let rows = poll.rows;
    // First, so it rides with the first batch whatever its size.
    let asked: Vec<BatchRow<u32>> = ask
        .then(identity_row)
        .into_iter()
        .chain(rows.iter().cloned())
        .collect();
    let room = client.batch_room(&address);
    let read = async {
        let tries = &poll.probes.tries;
        let way = Way::to(client.low_level(), client.limits(), &address, tries).await?;
        isolate::read(&way, room, &asked, rpm, &poll.probes).await
    };
    let mut read = read.await;
    if read.as_ref().is_ok_and(|read| read.read.refused_rpm) {
        client.refuse_rpm(&address);
    }
    let riders_refused = read.as_mut().ok();
    let riders_refused = riders_refused.and_then(|read| read.read.riders_refused.take());
    let mut together = Vec::new();
    let (mut read_rows, stopped, found) = match read {
        Ok(Isolated { mut read, found }) => {
            client.batch_answered(&address, read.answered);
            let keys = |rows: Range<usize>| asked[rows].iter().map(|row| row.key).collect();
            together.extend(read.together.drain(..).map(keys));
            // A row read only in part counts as not read: its point gets
            // the poll's error, not half a reading.
            if read.partial {
                read.rows.pop();
            }
            (read.rows, read.stopped, found)
        }
        Err(error) => (Vec::new(), Some(error), None),
    };
    let identity = read_rows
        .iter()
        .position(|(key, _)| *key == IDENTITY_ROW)
        .map(|at| read_rows.remove(at).1);
    let answered = identity
        .as_ref()
        .and_then(|rows| rows.as_deref().ok())
        .and_then(named);
    // Answered with no instance (an error, or left out), or its batch
    // failed with it and was asked again without it.
    let unnamed = match &identity {
        Some(rows) => Some(Riders {
            error: unnamed(rows.as_deref().unwrap_or_default()),
            blamed: true,
        }),
        None => riders_refused,
    };
    let unnamed = unnamed.filter(|_| ask && answered.is_none());
    let unnamed =
        unnamed.map(
            |riders| match riders.blamed && client.unnamed(&address, &riders.error) {
                true => NameAnswer::Refused,
                false => NameAnswer::Unsaid,
            },
        );
    let settled = |key: &u32| {
        read_rows.iter().any(|(read, _)| read == key)
            || found
                .as_ref()
                .is_some_and(|found| found.silent.contains(key) || found.unasked.contains(key))
    };
    let unread = match stopped {
        Some(_) => rows
            .iter()
            .map(|row| row.key)
            .filter(|key| !settled(key))
            .collect(),
        None => Vec::new(),
    };
    Polled {
        // The hub keeps these rows past the poll: an RPM answer's values are
        // copied out of it, a ReadProperty value keeps its own buffer.
        rows: read_rows
            .into_iter()
            .map(|(key, rows)| (key, rows.map(kept)))
            .collect(),
        stopped,
        unread,
        found,
        together,
        answered,
        unnamed,
        table: client.instance_at(&address).await,
    }
}

/// The instance the discovery table, or a read by the wildcard instance,
/// names at `address` now, after announcements there were missed. Sends
/// nothing.
pub(super) async fn verify<T: TransportPort + 'static>(
    inner: Arc<Inner<T>>,
    address: DeviceAddress,
) -> Option<u32> {
    inner.client.instance_at(&address).await
}

/// Ask the device at `address` which instance it is (#2603): one
/// ReadProperty of its Device object's Object_Identifier by the wildcard
/// instance, or, for a device that refused that before, of `watched`'s
/// Device object, which only that device has. Through the device's gate
/// and the client's rate, as any request.
pub(super) async fn confirm<T: TransportPort + 'static>(
    inner: Arc<Inner<T>>,
    address: DeviceAddress,
    watched: u32,
) -> Answer {
    inner.client.which_at(&address, watched, silence).await
}

/// [`confirm`], asked whether device `watched` is still at `address` now
/// that another address names itself so (#2812): only a request timing out
/// is its silence ([`left_silence`]).
pub(super) async fn still_there<T: TransportPort + 'static>(
    inner: Arc<Inner<T>>,
    address: DeviceAddress,
    watched: u32,
) -> Answer {
    inner.client.which_at(&address, watched, left_silence).await
}

/// What the device at `address` answers, asked which instance it is by the
/// wildcard instance (one request), unless it refused that within the hour.
pub(super) async fn name<T: TransportPort + 'static>(
    inner: Arc<Inner<T>>,
    address: DeviceAddress,
) -> NameAnswer {
    let client = &inner.client;
    if client.wildcard_refused(&address) {
        return NameAnswer::Unasked;
    }
    NameAnswer::from(&client.ask_instance(&address).await)
}

/// Whether the device at `address` has device `instance`'s Device object:
/// one ReadProperty of its Object_Identifier ([`Answer::Has`], with the
/// instance the answer holds); another answers that it has no such object
/// ([`Answer::Not`]). Through the device's gate and the client's rate.
pub(super) async fn probe<T: TransportPort + 'static>(
    inner: Arc<Inner<T>>,
    address: DeviceAddress,
    instance: u32,
) -> Answer {
    inner.client.has_device(&address, instance, silence).await
}

/// A device's Time_Of_Device_Restart, as read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Restart {
    /// Its encoded value.
    At(Vec<u8>),
    /// The device has no such property, or wouldn't give it.
    Absent,
    /// The device has no Device object of the instance read.
    NoDevice,
    /// No answer.
    Silent,
}

/// Read device `instance`'s Time_Of_Device_Restart at `address`, once.
pub(super) async fn restart_time<T: TransportPort + 'static>(
    inner: Arc<Inner<T>>,
    address: DeviceAddress,
    instance: u32,
) -> Restart {
    let Ok(device) = ObjectIdentifier::new(ObjectType::DEVICE, instance) else {
        return Restart::NoDevice;
    };
    let property = PropertyIdentifier::TIME_OF_DEVICE_RESTART;
    let reader = inner.client.reader(&address, Some(instance));
    match reader
        .rp(device, property, None)
        .await
        .map_err(device_error)
    {
        Ok(raw) => Restart::At(raw),
        Err(error) if unreachable(&error) || failed_locally(&error) => Restart::Silent,
        Err(error) => match error.remote() {
            Some(RemoteError::Error { code, .. }) if code == ErrorCode::UNKNOWN_OBJECT => {
                Restart::NoDevice
            }
            _ => Restart::Absent,
        },
    }
}

/// How a [`cancel`] ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CancelEnd {
    /// The device answered it, taking it or refusing it: it holds nothing.
    Answered,
    /// It went out and the device left it unanswered: the device may hold
    /// the subscription still, and backs off.
    Unanswered,
    /// Nothing went out, the client or its link failing it here: the
    /// device holds what it held, and said nothing to back off for.
    Unsent,
}

/// Cancel `point`'s subscription, held or possibly made: stop renewing it,
/// then send a subscription of the service it `sends` with neither a
/// lifetime nor the confirmed flag, which the device takes as a
/// cancellation, to `target`, the way the subscription went. It takes the
/// device's turn first, so no renewal is in flight when the renewals stop.
/// It waits [`CANCEL_WAIT`] for that turn, then as long again for the
/// answer. Not charged to the hub's bucket. How it ended.
pub(super) async fn cancel<T: TransportPort + 'static>(
    inner: Arc<Inner<T>>,
    process: u32,
    (point, sends, address): (Point, Watched, DeviceAddress),
    target: Station,
    managed: Option<ManagedCovSubscription>,
) -> CancelEnd {
    let client = inner.client.low_level();
    let limits = inner.client.limits();
    // A turn that doesn't come is no silence of the device's: requests kept
    // together may hold it for longer than this waits (#3231).
    let turn = tokio::time::timeout(CANCEL_WAIT, limits.turn(&address)).await;
    let Ok(Ok(_turn)) = turn else {
        tracing::debug!(
            "watch of {point}: the cancel didn't get its turn; it ends with its lifetime"
        );
        return CancelEnd::Unsent;
    };
    let cancel = async {
        if let Some(managed) = managed {
            managed.stop().await;
        }
        match sends {
            Watched::Object => client.unsubscribe_cov(&target, process, point.object).await,
            Watched::Property { property, index } => {
                client
                    .unsubscribe_cov_property(&target, process, point.object, property, index)
                    .await
            }
        }
    };
    match tokio::time::timeout(CANCEL_WAIT, cancel).await {
        Ok(Ok(())) => {
            tracing::debug!("watch of {point}: COV subscription cancelled");
            CancelEnd::Answered
        }
        Ok(Err(error)) => {
            tracing::debug!(
                "watch of {point}: the cancel failed ({error}); it ends with its lifetime"
            );
            if unreachable(&error) {
                CancelEnd::Unanswered
            } else if failed_locally(&error) {
                CancelEnd::Unsent
            } else {
                CancelEnd::Answered
            }
        }
        Err(_) => {
            tracing::debug!(
                "watch of {point}: the cancel took too long; it ends with its lifetime"
            );
            CancelEnd::Unanswered
        }
    }
}

/// Where the device last at `address`, claiming `instance`, may answer
/// now, after a request there went unanswered (see
/// [`Client::relocated`](crate::Client)): a candidate, which moves no
/// handle; `None` while it may still be there.
pub(super) async fn locate<T: TransportPort + 'static>(
    inner: Arc<Inner<T>>,
    address: DeviceAddress,
    instance: u32,
) -> Option<DeviceAddress> {
    inner.client.relocated(instance, &address).await
}
