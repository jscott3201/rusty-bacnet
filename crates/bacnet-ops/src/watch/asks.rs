//! The hub's extra asks (#3188): the requests its scheduler sends beside a
//! device's polls and starts, to tell a silent device from a silent object
//! or a request too large for it.
//!
//! Each has as many attempts as the device needs ([`Tries`]) unless the
//! scheduler says how many, one for nearly every device, so it waits one
//! APDU timeout at most from when it goes out. It is charged to the hub and
//! recorded as [`Origin::WatchPoll`], whatever job it belongs to.
//! [`isolate`] says how a device's answers and silences are read.
//!
//! [`Tries`]: crate::client::tries::Tries

use std::sync::Arc;

use bacnet_client::client::outcome::Origin;
use bacnet_client::host::with_origin;
use bacnet_transport::port::TransportPort;
use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::error::Error;

use super::hub::Inner;
use super::hub::first::state_texts;
use super::jobs::{First, IDENTITY_ROW};
use super::shared::Shared;
use super::support::NameAnswer;
use crate::client::batch::BatchRow;
use crate::client::batch::isolate::{self, Ask, Found, ProbeEnd, Probed, Probes, Reply, Way};
use crate::client::tries::{Attempts, Tries};
use crate::device::DeviceAddress;
use crate::device::confirm::{named, unnamed};
use crate::format::RawRow;

/// What came of points asked alone.
#[derive(Debug)]
pub(super) struct Alone {
    /// The asks sent, in order, each with its point; one left unanswered is
    /// the last.
    pub(super) replies: Vec<(u32, Reply)>,
    /// What the probes after it found; `None` when none was needed.
    pub(super) probed: Option<Probed<u32>>,
}

/// Whether the device at `address` is there, as `probes` tell. Not knowing
/// the way there any more is no answer either.
pub(super) async fn probe<T: TransportPort + 'static>(
    inner: Arc<Inner<T>>,
    address: DeviceAddress,
    probes: Probes<u32>,
) -> Probed<u32> {
    let client = &inner.client;
    let probe = async {
        match Way::to(client.low_level(), client.limits(), &address, &probes.tries).await {
            Ok(way) => way.probe(&probes, |_| false).await,
            Err(error) => Probed {
                missed: Vec::new(),
                end: ProbeEnd::Silent(Some(error)),
            },
        }
    };
    with_origin(Origin::WatchPoll, probe).await
}

/// What an ask of a point alone follows: so what it says of the device that
/// nothing comes, or that the client knows no way to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum After {
    /// A request the device left unanswered. No way to it is its silence
    /// too.
    Unanswered,
    /// Answers, for all that is known. Nothing back is silence, and probed.
    /// But the way to a quiet device may be forgotten though it is there:
    /// then the ask wasn't sent, and says nothing.
    Answers,
    /// The silence of this object, the device being there. Nothing back is
    /// no news, and no way says nothing.
    Known,
}

/// Send `asks` to the device at `address` one after another, each with
/// `attempts`, up to the first left unanswered. That one is followed by
/// `probes`, as the device may have gone since its last answer, unless it is
/// known to be the object's silence. `after` says what they follow.
pub(super) async fn alone<T: TransportPort + 'static>(
    inner: Arc<Inner<T>>,
    address: DeviceAddress,
    (asks, attempts, after): (Vec<Ask<u32>>, Attempts, After),
    probes: Probes<u32>,
) -> Alone {
    let client = &inner.client;
    let mut found = Alone {
        replies: Vec::with_capacity(asks.len()),
        probed: None,
    };
    let ask = async {
        let way = match Way::to(client.low_level(), client.limits(), &address, &probes.tries).await
        {
            Ok(way) => way,
            Err(error) => {
                let reply = match error {
                    // As in [`probe`]: the device is gone.
                    Error::UnknownDevice { .. } if after == After::Unanswered => {
                        found.probed = Some(Probed {
                            missed: Vec::new(),
                            end: ProbeEnd::Silent(None),
                        });
                        Reply::Nothing(error)
                    }
                    _ => Reply::Failed(error),
                };
                found
                    .replies
                    .extend(asks.first().map(|ask| (ask.key, reply)));
                return;
            }
        };
        for ask in &asks {
            let reply = way.ask(ask, attempts).await;
            let go_on = matches!(reply, Reply::Answer(_));
            let silent = matches!(reply, Reply::Nothing(_));
            found.replies.push((ask.key, reply));
            if silent && after != After::Known {
                found.probed = Some(way.probe(&probes, |key| *key == ask.key).await);
            }
            if !go_on {
                return;
            }
        }
    };
    with_origin(Origin::WatchPoll, ask).await;
    found
}

/// Send the device at `address` one ReadPropertyMultiple for `rows` with
/// `attempts`: the test of a limit its silence taught. The values are
/// dropped.
///
/// # Errors
///
/// The request's failure, the device's silence included.
pub(super) async fn large<T: TransportPort + 'static>(
    inner: Arc<Inner<T>>,
    address: DeviceAddress,
    (rows, attempts): (Vec<BatchRow<u32>>, Attempts),
    tries: Tries,
) -> Result<(), Error> {
    let client = &inner.client;
    let ask = async {
        let way = Way::to(client.low_level(), client.limits(), &address, &tries).await?;
        way.batch(&rows, attempts).await.map(drop)
    };
    with_origin(Origin::WatchPoll, ask).await
}

/// What a run of probes in `found` was answered to the question which
/// instance the device is, the last one, if one asked it. Nothing is marked
/// for it: that is the scheduler's.
pub(super) fn named_by(found: &Found<u32>) -> Option<NameAnswer> {
    let answered = found
        .probed
        .iter()
        .rev()
        .find_map(|probed| match &probed.end {
            ProbeEnd::Answered(IDENTITY_ROW, value) => Some(value.clone()),
            _ => None,
        });
    let rows = [(PropertyIdentifier::OBJECT_IDENTIFIER, answered?)];
    let named = named(&rows).ok_or_else(|| unnamed(&rows));
    Some(NameAnswer::from(&named))
}

/// What came of a point's first read once its request went unanswered.
pub(super) struct Rescued {
    /// Its rows, or why there are none: `error`, or the client's own
    /// failure since.
    pub(super) first: Result<Vec<RawRow>, Error>,
    pub(super) found: Found<u32>,
}

/// Go on after `shared`'s first read, as `first` has it, went unanswered
/// with `error`: a ReadPropertyMultiple when `whole`, and a ReadProperty
/// otherwise. `probes` tell whether the device is there; if so, the point
/// is asked alone, its state texts last when its settings want them.
pub(super) async fn rescue<T: TransportPort + 'static>(
    inner: &Inner<T>,
    (shared, address): (&Shared, &DeviceAddress),
    first: &First,
    (error, whole): (Error, bool),
    probes: &Probes<u32>,
) -> Result<Rescued, Error> {
    let client = &inner.client;
    let row = first.row(shared.process, shared.point.object);
    let rescue = async {
        let way = Way::to(client.low_level(), client.limits(), address, &probes.tries).await?;
        let mut alone = isolate::row(&way, &row, whole, probes).await;
        let found = alone.found.take().expect("an unanswered request was given");
        let read = alone.read.rows.pop().and_then(|(_, rows)| rows.ok());
        let Some(mut rows) = read else {
            let first = Err(alone.read.stopped.unwrap_or(error));
            return Ok(Rescued { first, found });
        };
        if inner.options.reads.state_texts {
            let mut reader = client.reader(address, None);
            // Two properties at most, but its last request for several
            // was left unanswered.
            reader.rpm &= !whole;
            let wanted = first.properties();
            let texts = state_texts(&mut reader, shared.point.object, &wanted);
            rows.extend(probes.tries.within(way.needed(), texts).await);
        }
        Ok(Rescued {
            first: Ok(rows),
            found,
        })
    };
    with_origin(Origin::WatchPoll, rescue).await
}
