//! The reads of a device's Time_Of_Device_Restart (#3233): in its polls, and
//! alone.
//!
//! In a poll it is a row that rides in the first request, as the question
//! which device answers does, of the same Device object: that of the wildcard
//! instance, or of the instance that the points name, beside its proof. It is
//! before the question, so it leaves first if the device fails the request or
//! finds it too large, and the question stays ([`Cut::Loose`]).

use bacnet_client::client::outcome::Origin;
use bacnet_client::host::with_origin;
use bacnet_transport::port::TransportPort;
use bacnet_types::enums::{ErrorCode, ObjectType, PropertyIdentifier};
use bacnet_types::primitives::ObjectIdentifier;

use super::super::hub::Inner;
use super::super::place::Place;
use crate::client::batch::isolate::{Found, Probed, Probes};
use crate::client::batch::proof::Unproven;
use crate::client::batch::{Asked, BatchRow, Batched, Cut, Missing, Rider};
use crate::client::tries::Attempts;
use crate::client::unreachable;
use crate::format::{PropertyError, RawRow};

/// The key of a poll's row that reads the time: no subscriber process
/// identifier is this one, nor [`IDENTITY_ROW`](super::IDENTITY_ROW).
pub(in crate::watch) const TIME_ROW: u32 = u32::MAX - 1;

const TIME: Asked = (PropertyIdentifier::TIME_OF_DEVICE_RESTART, None);

/// The row of the time of `device`; `rides` in a poll, or else asked alone.
fn time_row(device: ObjectIdentifier, rides: bool) -> BatchRow<u32> {
    BatchRow {
        key: TIME_ROW,
        object: device,
        wanted: vec![TIME],
        one_by_one: usize::from(!rides),
        origin: None,
        cut: match rides {
            true => Cut::Loose,
            false => Cut::No,
        },
    }
}

/// The row that asks the device at `place` for its time in a poll.
pub(super) fn riding(place: &Place) -> BatchRow<u32> {
    let device = match place.proof {
        Some(proof) => proof.device(),
        None => ObjectIdentifier::new(ObjectType::DEVICE, ObjectIdentifier::WILDCARD_INSTANCE)
            .expect("the wildcard instance is a valid instance"),
    };
    time_row(device, true)
}

/// What came of the time in a poll.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(in crate::watch) enum InPoll {
    /// It wasn't asked.
    #[default]
    Unasked,
    /// Nor was it here, and the device answered the first request whole, that
    /// said which device it is.
    Whole,
    /// Its encoded value.
    At(Vec<u8>),
    /// The device answered it with an error, or not at all.
    Refused,
    /// The device failed the request with it, or found that too large, and
    /// answered the same without.
    Unfit,
    /// The device failed the request with it, and the same without.
    Failed,
    /// Its request went unanswered.
    Lost,
}

impl InPoll {
    /// The same of a poll that asked which device answers too, and was given
    /// no name: that the device doesn't give the time of the wildcard instance
    /// says nothing of its own (#3343).
    pub(super) fn of_no_name(self) -> Self {
        match self {
            Self::Refused | Self::Unfit => Self::Unasked,
            time => time,
        }
    }
}

/// What came of the time in a poll: its row, taken from the `rows` read, or
/// what became of its request, as the riders `refused` and what was `found` of
/// an unanswered one say. It is of the device that the same answer names or
/// proves. A device that turned out to take no ReadPropertyMultiple, by `rpm`,
/// wasn't asked for it. `whole` says whether the poll's first request asked
/// for that and was answered as it was sent.
pub(super) fn in_poll(
    rows: &mut Vec<(u32, Result<Vec<RawRow>, Missing>)>,
    (refused, rpm): (&[Rider<u32>], bool),
    found: Option<&Found<u32>>,
    whole: bool,
) -> InPoll {
    if let Some(at) = rows.iter().position(|(key, _)| *key == TIME_ROW) {
        let value = rows.remove(at).1.ok().and_then(|mut rows| rows.pop());
        return match value {
            Some((_, Ok(value))) => InPoll::At(value.to_vec()),
            _ => InPoll::Refused,
        };
    }
    match refused.iter().find(|rider| rider.key == TIME_ROW) {
        Some(rider) if rider.blamed => InPoll::Unfit,
        Some(_) if rpm => InPoll::Failed,
        Some(_) => InPoll::Unasked,
        None if found.is_some_and(|found| found.asked_for(&TIME_ROW)) => InPoll::Lost,
        None if whole => InPoll::Whole,
        None => InPoll::Unasked,
    }
}

/// A device's time, asked for alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::watch) enum Restart {
    /// Its encoded value.
    At(Vec<u8>),
    /// The device has no such property, or wouldn't give it.
    Absent,
    /// The device has no Device object of the instance read.
    NoDevice,
    /// No answer.
    Silent,
    /// The client or its link failed the request itself.
    Failed,
    /// A device answered, and didn't prove to be that one (#3234).
    Unproven(Unproven),
}

impl Restart {
    /// What `read`, for the time alone, came to: with a proof, if it `proves`
    /// the device.
    fn of(mut read: Batched<u32>, proves: bool) -> Self {
        if let Some(unproven) = read.unproven {
            return Self::Unproven(unproven);
        }
        if let Some(error) = &read.stopped {
            return match unreachable(error) {
                true => Self::Silent,
                false => Self::Failed,
            };
        }
        let rows = read.rows.pop().and_then(|(_, rows)| rows.ok());
        match rows.and_then(|mut rows| rows.pop()) {
            Some((_, Ok(value))) => Self::At(value.to_vec()),
            Some((_, Err(error))) if !proves && is_unknown_object(&error) => Self::NoDevice,
            _ => Self::Absent,
        }
    }
}

fn is_unknown_object(error: &PropertyError) -> bool {
    let code = error.class_code().map(|(_, code)| code);
    code == Some(ErrorCode::UNKNOWN_OBJECT)
}

/// Read device `instance`'s time at `place`, sent with `attempts`: by
/// ReadProperty, or with the proof that the points of an instance need. If
/// nothing comes, `probes` tell whether the device is there, unless it is
/// known to be silent; what they found comes with it.
pub(in crate::watch) async fn alone<T: TransportPort + 'static>(
    inner: &Inner<T>,
    place: &Place,
    (instance, attempts): (u32, Attempts),
    (probes, silent): (Probes<u32>, bool),
) -> (Restart, Option<Probed<u32>>) {
    let client = &inner.client;
    let Ok(device) = ObjectIdentifier::new(ObjectType::DEVICE, instance) else {
        return (Restart::NoDevice, None);
    };
    let read = async {
        let Ok(way) = place.way(client, &probes.tries).await else {
            return (Restart::Failed, None);
        };
        let proves = place.proof.is_some();
        let rpm = proves && !client.refused_rpm(&place.address);
        let room = client.batch_room(&place.address);
        let row = [time_row(device, false)];
        let time = match way.each(&row, room, (rpm, attempts)).await {
            Ok(read) => Restart::of(read, proves),
            Err(_) => Restart::Failed,
        };
        let probed = match time == Restart::Silent && !silent {
            true => Some(way.probe(&probes, |key| *key == TIME_ROW).await),
            false => None,
        };
        (time, probed)
    };
    with_origin(Origin::WatchPoll, read).await
}
