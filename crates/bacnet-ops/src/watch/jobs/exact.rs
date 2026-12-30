//! The jobs of a point that names its device's instance with its address
//! (#3234): its start, and the read of when its device restarted.
//!
//! Every request for a value goes by a way that proves its device
//! ([`Place::way`]), so what comes back is of that device or isn't there.
//! Nothing else says which device answers: not the wildcard instance, the
//! discovery table or what the client remembers of the address, and none of
//! them is asked here.
//!
//! | Request of a start | Its proof |
//! |---|---|
//! | the first read, be it of one property | in the request; by ReadProperty before and after |
//! | the same after a silence, property by property | the probe that follows the silence, and then as above |
//! | the state texts | in a request of their own |
//! | the subscription | the first read's; a refusal counts only with one asked after it |

use std::sync::Arc;

use bacnet_client::client::outcome::Origin;
use bacnet_client::host::with_origin;
use bacnet_transport::port::TransportPort;
use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::error::Error;
use bacnet_types::primitives::ObjectIdentifier;

use super::super::asks;
use super::super::hub::Inner;
use super::super::place::Place;
use super::super::shared::Shared;
use super::super::support::NameAnswer;
use super::{Asking, First, Outcome, Restart, Round, Started, Subscribed, kept, subscribe_point};
use crate::client::batch::isolate::{self, Found, Isolated, ProbeEnd, Probes, Way};
use crate::client::batch::proof::Unproven;
use crate::client::batch::{Asked, BatchRow, Batched, Cut, When};
use crate::client::tries::{Attempts, Tries};
use crate::client::unreachable;
use crate::device::DeviceAddress;
use crate::format::{RawRow, StateTexts};
use crate::limits::charged;

/// What came of a point's first read.
struct Read {
    first: Result<Vec<RawRow>, Error>,
    found: Option<Found<u32>>,
    unproven: Option<Unproven>,
    /// [`Started::size`].
    size: usize,
    /// A request for all of it at once is what went unanswered, if one did.
    whole: bool,
    /// When its last value came.
    came: Option<When>,
}

/// Start `shared`'s point at `place`, as [`start`](super::start) does one of
/// a device that doesn't have to prove which it is.
pub(super) async fn start<T: TransportPort + 'static>(
    inner: &Arc<Inner<T>>,
    shared: &Arc<Shared>,
    place: &Place,
    asking: Asking,
) -> Started {
    let client = &inner.client;
    let address = &place.address;
    let (exact, sends) = (shared.point.device.exact(), &shared.sends());
    let known = client.cov_known_of(address, exact, sends);
    let nothing = || Started::nothing(None, false, known);
    // No route: nothing is sent, and the point waits for one.
    let Ok(way) = place.way(client, &asking.probes.tries).await else {
        return nothing();
    };
    // Before anything is sent, as for any start.
    shared.lock().target = Some(way.path().clone());
    let wanted = First::of(&inner.options, &shared.point, shared.increment, asking.mute);
    let row = wanted.row(shared.process, shared.point.object);
    let mut read = first(inner, &way, place, &row, &asking.probes, {
        (asking.round, asking.attempts, asking.whole)
    })
    .await;
    if read.first.is_ok() && read.unproven.is_none() && inner.options.reads.state_texts {
        let object = shared.point.object;
        texts(inner, (&way, place), &wanted, object, &mut read).await;
    }
    // Before the proof that followed it, and the state texts.
    let read_at = read.came;
    if read.unproven == Some(Unproven::Refuted) || read.first.is_err() {
        return Started {
            first: Some(read.first),
            read_at,
            found: read.found,
            whole: read.whole,
            unproven: read.unproven,
            ..nothing()
        };
    }
    let increment = match &mut read.first {
        Ok(rows) => wanted.complete(rows),
        Err(_) => None,
    };
    let slot = (asking.slot, known);
    let tries = &asking.probes.tries;
    let renewed_by = (tries, &asking.renewal_doubt);
    let mut subscribed = subscribe_point(inner, address, shared, slot, renewed_by).await;
    // The word of whoever answered: it counts only if a proof asked for
    // after it holds.
    let refused = matches!(&subscribed.outcome, Outcome::Asked(Err(error)) if answers(error));
    let mut unproven = None;
    if refused {
        let proof = Probes::of_the_proof(1, false, tries.clone());
        let probed = with_origin(Origin::WatchPoll, way.probe(&proof, |_: &u32| false)).await;
        match probed.end {
            ProbeEnd::Proved(Ok(())) | ProbeEnd::Answered(..) => {}
            ProbeEnd::Proved(Err(why)) => {
                unproven = Some(why);
                (subscribed.observed, subscribed.cov) = (None, known);
            }
            // As if the subscription had no answer.
            ProbeEnd::Silent(error) => {
                let error = error.unwrap_or_else(|| lost(inner));
                subscribed = Subscribed::not_asked(Outcome::Asked(Err(error)), known);
            }
            ProbeEnd::Failed(error) => {
                subscribed = Subscribed::not_asked(Outcome::Asked(Err(error)), known);
            }
        }
    }
    if let (Some(accepted), Some(exact)) = (subscribed.observed, exact) {
        client.cov_observed_of(address, exact, sends, accepted);
    }
    Started {
        first: Some(read.first),
        read_at,
        increment,
        outcome: subscribed.outcome,
        asked_again: subscribed.asked_again,
        cov: subscribed.cov,
        found: read.found,
        size: read.size,
        serves: read.size > 0,
        whole: read.whole,
        unproven,
        ..nothing()
    }
}

/// Whether `error` is an answer.
fn answers(error: &Error) -> bool {
    !unreachable(error) && !crate::client::failed_locally(error)
}

/// The error of a request the device left unanswered.
fn lost<T: TransportPort + 'static>(inner: &Inner<T>) -> Error {
    Error::Timeout(inner.client.low_level().apdu_timeout())
}

/// The first read of a point, as its `row` has it, in the round of its search
/// it is in, if any, with so many attempts; for the second, whether the first
/// asked for all it reads at once.
async fn first<T: TransportPort + 'static>(
    inner: &Inner<T>,
    way: &Way<'_, T>,
    place: &Place,
    row: &BatchRow<u32>,
    probes: &Probes<u32>,
    (round, attempts, whole): (Option<Round>, Attempts, bool),
) -> Read {
    let client = &inner.client;
    let address = &place.address;
    let rows = std::slice::from_ref(row);
    let rpm = !client.refused_rpm(address);
    let room = client.batch_room(address);
    let read = match round {
        None => isolate::read_with(way, room, rows, (rpm, attempts), probes).await,
        Some(Round::First) => match way.each(rows, room, (rpm, attempts)).await {
            Ok(read) => Ok(once(inner, place, (row.key, read), probes).await),
            Err(error) => Err(error),
        },
        // Its first round was one request for all of it, or as good as that.
        Some(Round::Second) => {
            let again = isolate::row(way, row, true, probes);
            Ok(with_origin(Origin::WatchPoll, again).await)
        }
    };
    let Isolated {
        mut read,
        mut found,
    } = match read {
        Ok(read) => read,
        Err(error) => {
            return Read {
                first: Err(error),
                found: None,
                unproven: None,
                size: 0,
                whole: false,
                came: None,
            };
        }
    };
    if read.refused_rpm {
        client.refuse_rpm(address);
    }
    if let Some(found) = &mut found {
        // A first ask by ReadProperty says nothing of the size.
        found.missed.take_if(|_| !whole);
    }
    let whole = read.unanswered().is_none_or(|(_, by_rpm)| by_rpm);
    let rows = match read.partial {
        true => None,
        false => read.rows.pop().map(|(_, rows)| rows),
    };
    let first = match rows {
        // One the answer left out was read all the same.
        Some(rows) => Ok(kept(rows.unwrap_or_default())),
        None => Err(read.stopped.unwrap_or_else(|| lost(inner))),
    };
    Read {
        first,
        found,
        unproven: read.unproven,
        size: read.answered,
        whole,
        came: read.came,
    }
}

/// `read` came of a point's first read alone, in the first round of its
/// group's search. If that went unanswered: whether the device is there.
async fn once<T: TransportPort + 'static>(
    inner: &Inner<T>,
    place: &Place,
    (process, mut read): (u32, Batched<u32>),
    probes: &Probes<u32>,
) -> Isolated<u32> {
    let silent = read.stopped.as_ref().is_some_and(unreachable);
    let found = match silent {
        true => Some(asks::once(inner, place, process, probes).await),
        false => None,
    };
    let last = found.as_ref().and_then(|found| found.probed.last());
    if let Some(ProbeEnd::Proved(Err(unproven))) = last.map(|probed| &probed.end) {
        read.unproven = Some(*unproven);
    }
    Isolated { read, found }
}

/// The state texts of `object`, for a point that asks for them and had
/// `wanted` read: only a nicety, so without an answer it has none. If a device
/// answers that doesn't prove to be the point's, nothing `read` before is its
/// either.
async fn texts<T: TransportPort + 'static>(
    inner: &Inner<T>,
    (way, place): (&Way<'_, T>, &Place),
    wanted: &First,
    object: ObjectIdentifier,
    read: &mut Read,
) {
    let known = wanted.properties();
    let texts = StateTexts::properties(object.object_type());
    let texts: Vec<Asked> = texts
        .iter()
        .filter(|property| !known.contains(property))
        .map(|property| (*property, None))
        .collect();
    let watched = known.first();
    let rows = read.first.as_ref();
    let has = rows.is_ok_and(|rows| rows.iter().any(|(property, _)| Some(property) == watched));
    if texts.is_empty() || wanted.single || !has {
        return;
    }
    let rows = [own_row(object, texts)];
    // Its last request for several went unanswered, if one did.
    let rpm = !inner.client.refused_rpm(&place.address) && read.found.is_none();
    let room = inner.client.batch_room(&place.address);
    let asked = way.each(&rows, room, (rpm, way.needed()));
    let Ok(mut asked) = with_origin(Origin::WatchPoll, asked).await else {
        return;
    };
    if let Some(unproven) = asked.unproven {
        read.unproven = Some(unproven);
        return;
    }
    if let (Ok(rows), Some((_, Ok(texts)))) = (&mut read.first, asked.rows.pop()) {
        rows.extend(kept(texts));
    }
}

/// A row for `wanted` of `object`, for a request of its own.
fn own_row(object: ObjectIdentifier, wanted: Vec<Asked>) -> BatchRow<u32> {
    BatchRow {
        key: OWN,
        object,
        one_by_one: wanted.len(),
        wanted,
        origin: None,
        cut: Cut::No,
    }
}

/// The key of a row whose request has no other.
const OWN: u32 = 0;

/// Which instance the device at `address` names itself, asked by the wildcard
/// one, as another than the points' answers there. What is remembered of the
/// address may be of the one before it, a refusal of that question too.
pub(in crate::watch) async fn other<T: TransportPort + 'static>(
    inner: Arc<Inner<T>>,
    address: DeviceAddress,
) -> NameAnswer {
    let account = Arc::clone(&inner.account);
    let named = charged(account, inner.client.ask_instance(&address)).await;
    NameAnswer::from(&named)
}

/// Read `property` of `device`, the one that has to prove itself at `place`:
/// when it restarted.
pub(super) async fn restart_time<T: TransportPort + 'static>(
    inner: &Inner<T>,
    place: &Place,
    (device, property): (ObjectIdentifier, PropertyIdentifier),
    tries: &Tries,
) -> Restart {
    let Ok(way) = place.way(&inner.client, tries).await else {
        return Restart::Silent;
    };
    let row = own_row(device, vec![(property, None)]);
    let rpm = !inner.client.refused_rpm(&place.address);
    let room = inner.client.batch_room(&place.address);
    let Ok(mut read) = way.each(&[row], room, (rpm, Attempts::Budget)).await else {
        return Restart::Silent;
    };
    if let Some(unproven) = read.unproven {
        return Restart::Unproven(unproven);
    }
    match read.rows.pop() {
        Some((_, Ok(rows))) if !read.partial => match rows.into_iter().next() {
            Some((_, Ok(time))) => Restart::At(time.to_vec()),
            _ => Restart::Absent,
        },
        Some((_, Err(_))) => Restart::Absent,
        _ => Restart::Silent,
    }
}
