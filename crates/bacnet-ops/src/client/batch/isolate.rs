//! Reading on past a request the device left unanswered (#3188), to tell
//! three faults apart that look the same from one silence:
//!
//! 1. **The device.** A probe follows the unanswered request at once: one
//!    small read of something else, up to as many in a row as the caller
//!    says, each of another target ([`Probes`]). Any answer, an Error, a
//!    Reject or an Abort included, shows that the device is there; a
//!    router's refusal is no answer of the device's. With no probe answered
//!    the read ends as it always did, the device silent.
//! 2. **One object, or one property.** The rows the read had left, those of
//!    the unanswered request first, are then read one at a time: each by a
//!    ReadPropertyMultiple of its own, and by ReadProperty of its watched
//!    property if that goes unanswered too. A row unanswered both ways is
//!    silent. One whose watched property answers is read property by
//!    property, and a property that goes unanswered then is silent.
//! 3. **The request's size.** When each row of the unanswered request
//!    answered so, its size may be why ([`Found::missed`]); what comes of
//!    that is for the client's memory ([`sizes`](crate::client::sizes)).
//!
//! Every ask here is sent once and so waits one APDU timeout at most, from
//! when it goes out ([`single_attempt`](bacnet_client::host::single_attempt)).
//! After [`MOST_UNANSWERED`] unanswered ones the read ends, the rows it
//! didn't come to unread and named ([`Found::unasked`]), so a device with
//! many silent objects doesn't hold up the rest for long.
//!
//! On a device that takes no ReadPropertyMultiple nothing asks a property
//! in two ways, so one that goes unanswered is asked once more: one lost
//! answer never makes it silent.

use bacnet_client::client::{BACnetClient, Station};
use bacnet_transport::port::TransportPort;
use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::error::Error;
use bacnet_types::primitives::ObjectIdentifier;
use bytes::Bytes;

use super::{
    Asked, Attempts, BatchRow, Batched, Missing, Read, Room, read_within, riding, rpm_batch, send,
    size,
};
use crate::client::{NEVER_STOPPED, RpmFailure, failed_locally, rpm_failure, unreachable};
use crate::device::{DeviceAddress, path_to};
use crate::format::{PropertyError, RawRow};
use crate::limits::RequestLimits;

/// The unanswered asks after which a read that went on past one ends.
const MOST_UNANSWERED: usize = 4;

/// One property to ask for by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Ask<K> {
    /// The caller's name for it.
    pub(crate) key: K,
    pub(crate) object: ObjectIdentifier,
    pub(crate) property: Asked,
}

/// What came of one ask.
#[derive(Debug)]
pub(crate) enum Reply {
    /// The device answered, with the value or its error.
    Answer(Result<Bytes, PropertyError>),
    /// Nothing came in one APDU timeout, or the way to the device refused
    /// the request.
    Nothing(Error),
    /// The client or its link failed the request itself: no word of the
    /// device's, nor its silence ([`failed_locally`]).
    Failed(Error),
}

/// What tells whether the device is there.
#[derive(Debug)]
pub(crate) struct Probes<K> {
    /// What the device answered when last asked, or was never asked, the
    /// best first. The rows the unanswered request asked for come after the
    /// others, as one may be why; one that only rode with them doesn't.
    pub(crate) targets: Vec<Ask<K>>,
    /// What it left unanswered when last asked, which comes after all of
    /// those.
    pub(crate) doubtful: Vec<Ask<K>>,
    /// How many unanswered in a row make the device silent.
    pub(crate) count: usize,
}

/// What a run of probes found.
#[derive(Debug)]
pub(crate) struct Probed<K> {
    /// The targets left unanswered, in order.
    pub(crate) missed: Vec<K>,
    pub(crate) end: ProbeEnd<K>,
}

/// How a run of probes ended.
#[derive(Debug)]
pub(crate) enum ProbeEnd<K> {
    /// The device answered the target of this key, with this.
    Answered(K, Result<Bytes, PropertyError>),
    /// No probe was answered: the device is silent. The last one's error,
    /// if there was a target.
    Silent(Option<Error>),
    /// The client or its link failed a probe itself.
    Failed(Error),
}

/// What a read that went on past an unanswered request found.
#[derive(Debug)]
pub(crate) struct Found<K> {
    /// Whether the device is there at all.
    pub(crate) probed: Probed<K>,
    /// The unanswered request asked for rows that only ride with others.
    pub(crate) rode: bool,
    /// The rows that went unanswered both ways.
    pub(crate) silent: Vec<K>,
    /// The properties that went unanswered both ways, of rows that didn't.
    pub(crate) mute: Vec<(K, Asked)>,
    /// The rows not come to, or not settled, when the read ended.
    pub(crate) unasked: Vec<K>,
    /// How many properties the unanswered request asked for, its riders'
    /// aside, when each of its rows answered alone.
    pub(crate) missed: Option<usize>,
}

/// What a read by [`read`] came to.
#[derive(Debug)]
pub(crate) struct Isolated<K> {
    /// The rows read. [`Batched::stopped`] is set when the device is
    /// silent, or when the client's own failure ended the read; and
    /// [`Batched::by_rpm`] and [`Batched::by_rp`] say how its batches were
    /// read, not the rows asked alone.
    pub(crate) read: Batched<K>,
    /// What was found of an unanswered request, if one was.
    pub(crate) found: Option<Found<K>>,
}

/// The way to the device the asks go to.
pub(crate) struct Way<'a, T: TransportPort + 'static> {
    client: &'a BACnetClient<T>,
    limits: &'a RequestLimits,
    device: &'a DeviceAddress,
    path: Station,
}

impl<'a, T: TransportPort + 'static> Way<'a, T> {
    /// The way to the device at `device`.
    ///
    /// # Errors
    ///
    /// No way there is known; nothing is sent.
    pub(crate) async fn to(
        client: &'a BACnetClient<T>,
        limits: &'a RequestLimits,
        device: &'a DeviceAddress,
    ) -> Result<Self, Error> {
        Ok(Self {
            client,
            limits,
            device,
            path: path_to(client, device).await?,
        })
    }

    /// One ReadProperty, sent once.
    pub(crate) async fn ask<K>(&self, ask: &Ask<K>) -> Reply {
        let (property, index) = ask.property;
        let request = self
            .client
            .read_property(&self.path, ask.object, property, index);
        match send(self.limits, self.device, Attempts::Once, None, request).await {
            // The client's owned value becomes the row's without a copy.
            Ok(ack) => Reply::Answer(Ok(Bytes::from(ack.property_value))),
            Err(error) if unreachable(&error) => Reply::Nothing(error),
            Err(error) if failed_locally(&error) => Reply::Failed(error),
            Err(error) => Reply::Answer(Err(PropertyError::from(error))),
        }
    }

    /// Whether the device is there, a request that asked for `failed` having
    /// gone unanswered: as many of `probes` as it says asked for one after
    /// another, until one is answered.
    pub(crate) async fn probe<K: Copy + PartialEq>(
        &self,
        probes: &Probes<K>,
        failed: impl Fn(&K) -> bool,
    ) -> Probed<K> {
        let (asked, others): (Vec<_>, Vec<_>) = probes
            .targets
            .iter()
            .partition(|target| failed(&target.key));
        let targets = others.into_iter().chain(asked).chain(&probes.doubtful);
        let targets = targets.cycle().take(probes.count);
        let mut missed = Vec::new();
        let mut last = None;
        for target in targets {
            let end = match self.ask(target).await {
                Reply::Answer(value) => ProbeEnd::Answered(target.key, value),
                Reply::Failed(error) => ProbeEnd::Failed(error),
                Reply::Nothing(error) => {
                    missed.push(target.key);
                    last = Some(error);
                    continue;
                }
            };
            return Probed { missed, end };
        }
        let end = ProbeEnd::Silent(last);
        Probed { missed, end }
    }

    /// One ReadPropertyMultiple for `batch`, sent once.
    ///
    /// # Errors
    ///
    /// The device's, the way's or the client's failure of the request.
    pub(crate) async fn batch<K: Copy>(&self, batch: &[BatchRow<K>]) -> Result<Read<K>, Error> {
        let at = (self.device, &self.path);
        rpm_batch(self.client, self.limits, at, batch, Attempts::Once).await
    }
}

/// Read `rows` of the device at `device` as [`super::read`] does, in
/// batches within its `room`, and go on past a request it leaves
/// unanswered: `probes` are the targets that tell whether it is there.
///
/// # Errors
///
/// As [`super::read`].
pub(crate) async fn read<K: Copy + PartialEq, T: TransportPort + 'static>(
    way: &Way<'_, T>,
    room: Room,
    rows: &[BatchRow<K>],
    rpm: bool,
    probes: &Probes<K>,
) -> Result<Isolated<K>, Error> {
    let at = (way.device, &way.path);
    let (client, limits) = (way.client, way.limits);
    let mut read = read_within(client, limits, at, room, rows, rpm, &NEVER_STOPPED).await?;
    let Some(unanswered) = read.unanswered.take() else {
        return Ok(Isolated { read, found: None });
    };
    // What the unanswered request already says of its first row.
    let before = if unanswered.rpm {
        Before {
            whole: unanswered.rows == 1,
            ..Before::default()
        }
    } else {
        let partial = std::mem::take(&mut read.partial);
        let part = partial.then(|| read.rows.pop()).flatten();
        Before {
            read: part.and_then(|(_, rows)| rows.ok()).unwrap_or_default(),
            asked: true,
            ..Before::default()
        }
    };
    let rpm = rpm && !read.refused_rpm;
    let left = &rows[unanswered.from..];
    let failed = (unanswered.rows, unanswered.rpm);
    Ok(go_on(way, (room, rpm), read, (left, failed), before, probes).await)
}

/// Read `row` alone after a request for it went unanswered: `whole` when
/// that was one request for all it reads, and otherwise a ReadProperty of
/// its watched property. `probes` tell whether the device is there.
pub(crate) async fn row<K: Copy + PartialEq, T: TransportPort + 'static>(
    way: &Way<'_, T>,
    row: &BatchRow<K>,
    whole: bool,
    probes: &Probes<K>,
) -> Isolated<K> {
    let before = Before {
        whole,
        asked: !whole,
        ..Before::default()
    };
    let rows = std::slice::from_ref(row);
    let left = (rows, (1, whole));
    go_on(
        way,
        (Room::default(), whole),
        Batched::none(),
        left,
        before,
        probes,
    )
    .await
}

/// Go on after a request went unanswered, that for the first `failed.0`
/// rows of `left`, a ReadPropertyMultiple when `failed.1`: with the probes,
/// and, one of them answered, the rows of `left` one at a time. `before` is
/// what is known of the first of them, and `read` what was read already.
async fn go_on<K: Copy + PartialEq, T: TransportPort + 'static>(
    way: &Way<'_, T>,
    (room, rpm): (Room, bool),
    mut read: Batched<K>,
    (left, failed): (&[BatchRow<K>], (usize, bool)),
    before: Before,
    probes: &Probes<K>,
) -> Isolated<K> {
    let batch = &left[..failed.0];
    let asked = |key: &K| {
        let key = *key;
        move |row: &BatchRow<K>| row.key == key && row.one_by_one > 0
    };
    let mut found = Found {
        probed: way.probe(probes, |key| batch.iter().any(asked(key))).await,
        rode: riding(batch) > 0,
        silent: Vec::new(),
        mute: Vec::new(),
        unasked: Vec::new(),
        missed: None,
    };
    if matches!(found.probed.end, ProbeEnd::Answered(..)) {
        read.stopped = None;
        let mut rest = Rest {
            way,
            rpm,
            room: room.row,
            unanswered: 0,
            found: &mut found,
        };
        if rest.rows(&mut read, left, before, failed.0).await && failed.1 {
            found.missed = Some(size(batch));
        }
    }
    Isolated {
        read,
        found: Some(found),
    }
}

/// What is known of a row before it is asked alone.
#[derive(Default)]
struct Before {
    /// A ReadPropertyMultiple of the row alone went unanswered.
    whole: bool,
    /// Its properties read so far, by ReadProperty.
    read: Vec<RawRow>,
    /// The next property went unanswered by ReadProperty.
    asked: bool,
}

/// How a row asked alone ended.
enum Alone {
    /// Read, and whether that is all it reads: a property left unanswered
    /// has no value, and one not come to isn't there.
    Read(Result<Vec<RawRow>, Missing>, bool),
    /// Unanswered both ways.
    Silent,
    /// The read ended before it was settled.
    Unsettled,
    /// The client or its link failed a request itself.
    Failed(Error),
}

/// The rows left after an unanswered request, asked one at a time.
struct Rest<'a, K, T: TransportPort + 'static> {
    way: &'a Way<'a, T>,
    /// The device takes ReadPropertyMultiple.
    rpm: bool,
    /// The most properties a row asks for in one: as the device's room
    /// has it, and below what a row of this read left unanswered whole
    /// though each of its properties answered.
    room: usize,
    /// The asks left unanswered so far.
    unanswered: usize,
    found: &'a mut Found<K>,
}

impl<K: Copy + PartialEq, T: TransportPort + 'static> Rest<'_, K, T> {
    /// Whether the read has left as many asks unanswered as it may.
    fn spent(&self) -> bool {
        self.unanswered >= MOST_UNANSWERED
    }

    /// Ask `rows`, the first of which are the unanswered request's
    /// `failed`; `before` is what that says of the first. Whether each of
    /// those answered alone, all it reads.
    async fn rows(
        &mut self,
        read: &mut Batched<K>,
        rows: &[BatchRow<K>],
        before: Before,
        failed: usize,
    ) -> bool {
        let started_rpm = self.rpm;
        let mut before = Some(before);
        let mut all = true;
        for (at, row) in rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.one_by_one > 0)
        {
            let mut whole = false;
            if self.spent() {
                self.found.unasked.push(row.key);
            } else {
                match self.row(row, before.take().unwrap_or_default()).await {
                    Alone::Read(values, complete) => {
                        whole = complete;
                        read.rows.push((row.key, values));
                    }
                    Alone::Silent => self.found.silent.push(row.key),
                    Alone::Unsettled => self.found.unasked.push(row.key),
                    Alone::Failed(error) => {
                        read.stopped = Some(error);
                        all = false;
                        break;
                    }
                }
            }
            all &= whole || at >= failed;
        }
        read.refused_rpm |= started_rpm && !self.rpm;
        all
    }

    /// Ask `row` alone: `before` is what is known of it.
    async fn row(&mut self, row: &BatchRow<K>, before: Before) -> Alone {
        let mut whole = before.whole;
        let fits = row.wanted.len() <= self.room;
        if self.rpm && fits && !whole {
            match self.way.batch(std::slice::from_ref(row)).await {
                Ok(mut read) => {
                    let read = read.pop().map_or(Err(Missing), |(_, read)| read);
                    return Alone::Read(read, true);
                }
                Err(error) if unreachable(&error) => {
                    self.unanswered += 1;
                    whole = true;
                }
                Err(error) if failed_locally(&error) => return Alone::Failed(error),
                // Answered, and as for any batch failed so, ReadProperty
                // is next.
                Err(error) => self.rpm &= rpm_failure(&error) != RpmFailure::Refused,
            }
        }
        // All it reads when its request may be too large, and otherwise as
        // much as one read by ReadProperty reads.
        let count = if whole || (self.rpm && !fits) {
            row.wanted.len()
        } else {
            row.one_by_one
        };
        let asked = before.asked.then_some(before.read.len());
        let mut values: Vec<_> = before.read.into_iter().map(Some).collect();
        values.resize_with(count, || None);
        // The watched property first, which says whether the object answers;
        // the values keep the order the row asks for them in.
        let watched = watched(&row.wanted[..count]);
        let order = std::iter::once(watched).chain((0..count).filter(|at| *at != watched));
        let mut complete = true;
        for at in order {
            if values[at].is_some() {
                continue;
            }
            // How often it went unanswered, in whichever way.
            let named = asked.is_some_and(|asked| asked == at || at == watched);
            let mut times = usize::from(whole) + usize::from(named);
            let property = row.wanted[at];
            let ask = Ask {
                key: row.key,
                object: row.object,
                property,
            };
            let value = loop {
                if self.spent() {
                    // The watched property alone makes a reading.
                    return match values[watched].is_some() {
                        true => Alone::Read(Ok(values.into_iter().flatten().collect()), false),
                        false => Alone::Unsettled,
                    };
                }
                match self.way.ask(&ask).await {
                    Reply::Answer(value) => break value,
                    Reply::Failed(error) => return Alone::Failed(error),
                    Reply::Nothing(_) => {
                        self.unanswered += 1;
                        times += 1;
                    }
                }
                if times >= 2 {
                    if at == watched {
                        return Alone::Silent;
                    }
                    self.found.mute.push((row.key, property));
                    complete = false;
                    break Err(PropertyError::NoValue);
                }
            };
            values[at] = Some((property.0, value));
        }
        if whole && complete {
            // Each property answered: the row's own request was too large,
            // and so is any as large.
            self.room = self.room.min(row.wanted.len() - 1);
        }
        Alone::Read(Ok(values.into_iter().flatten().collect()), complete)
    }
}

/// The place of the property a row is read for among those it asks for: an
/// object's Present_Value, if that is one, and otherwise the first.
fn watched(wanted: &[Asked]) -> usize {
    let value = (PropertyIdentifier::PRESENT_VALUE, None);
    wanted.iter().position(|asked| *asked == value).unwrap_or(0)
}
