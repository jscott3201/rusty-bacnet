//! Batched reads of one device's properties: the watch hub's polls (from
//! the TUI's watch list, #2115) and [`Device::read_many`] (#2560).
//!
//! The rows are read together: by ReadPropertyMultiple, up to
//! [`MAX_BATCH`] rows a request, each row its own access specification, or
//! by ReadProperty once the device has refused RPM (Clause 15.5). A batch
//! whose answer would be too large is asked again a row at a time; any
//! other batch the device fails as a whole is read by ReadProperty for
//! this read only, so one bad object can't put errors on its neighbours. A
//! device that stops answering ends the read, keeping the rows read before
//! it, and of a row read property by property the properties read before
//! it. Every request takes its own turn at the device's gate under the
//! shared [`RequestLimits`].
//!
//! The hub's polls go on past a request left unanswered ([`isolate`],
//! #3188), to tell a silent device from one silent object or a request too
//! large; the other reads end there.
//!
//! A read may carry the proof that the device is the one of an instance, and
//! then gives no value without it ([`proof`], #3234).
//!
//! [`Device::read_many`]: crate::Device::read_many

use std::collections::VecDeque;
use std::future::Future;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use bacnet_client::client::outcome::Origin;
use bacnet_client::client::{BACnetClient, Station};
use bacnet_client::host::with_origin;
use bacnet_transport::port::TransportPort;
use bacnet_types::constructed::{PropertyReference, ReadAccessSpecification};
use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::error::Error;
use bacnet_types::primitives::ObjectIdentifier;
use bytes::Bytes;
use tokio::time::Instant;

use super::contact::{self, in_turns};
use super::tries::{Attempts, Tries};
use super::{ReadVia, RpmFailure, failed_locally, rpm_failure, unreachable};
use crate::device::{DeviceAddress, path_to};
use crate::format::{PropertyError, RawRow};
use crate::limits::RequestLimits;

pub(crate) mod isolate;
mod matching;
pub(crate) mod proof;
pub(crate) use matching::is_element;
use proof::{Open, Proof, Proved, Told, Unproven};

/// Rows read by one ReadPropertyMultiple.
pub(crate) const MAX_BATCH: usize = 16;

/// Properties one ReadPropertyMultiple asks for at most, all its rows
/// together: a batch ends at [`MAX_BATCH`] rows or here, whichever comes
/// first, so rows that read many properties make smaller batches.
pub(crate) const MAX_BATCH_PROPERTIES: usize = 32;

/// A property a row reads, with its array element if one.
pub(crate) type Asked = (PropertyIdentifier, Option<u32>);

/// How large the device takes a ReadPropertyMultiple, in properties.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Room {
    /// The most a batch of several rows asks for.
    pub(crate) batch: usize,
    /// The most a row asks for in one request: a row that reads more is
    /// read property by property, all it reads.
    pub(crate) row: usize,
}

impl Default for Room {
    /// Nothing known of the device: [`MAX_BATCH_PROPERTIES`], and a row
    /// however large.
    fn default() -> Self {
        Self {
            batch: MAX_BATCH_PROPERTIES,
            row: usize::MAX,
        }
    }
}

/// Which rows a row of a batch shares its request with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Cut {
    /// Those before it, while there is room.
    #[default]
    No,
    /// Those after it only: it starts a batch.
    Before,
    /// None, and it is read property by property, all it reads: even a
    /// request for it alone goes unanswered.
    Apart,
    /// Those after it, for a row that only rides with them
    /// ([`BatchRow::one_by_one`]), until their answer is too large: then it
    /// leaves before they are asked apart (#3233).
    Loose,
}

/// One row of a batch: what it reads of which object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BatchRow<K> {
    /// The caller's name for the row.
    pub(crate) key: K,
    /// The object read.
    pub(crate) object: ObjectIdentifier,
    /// The properties a ReadPropertyMultiple asks for, each with its array
    /// element if one; the first is the watched one when only that is read
    /// one by one.
    pub(crate) wanted: Vec<Asked>,
    /// How many of `wanted`, from the first, are read one by one by
    /// ReadProperty when RPM isn't used. None for a row that only rides in
    /// a ReadPropertyMultiple with other rows (the watch hub's question of
    /// which device answers, #2603): put first, it joins the first batch
    /// without counting toward its limits and is never asked alone, so it
    /// costs no request of its own; a batch the device fails with it is
    /// asked again without it, the first of several leaving first
    /// ([`Batched::riders_refused`]).
    pub(crate) one_by_one: usize,
    /// Who a request reading this row is recorded as made by
    /// ([`with_origin`]): a request whose rows, riders aside, all name one
    /// origin runs under it; any other runs under the caller's own. `None`
    /// names none.
    pub(crate) origin: Option<Origin>,
    /// Where the watch hub cuts what a device never answers in one request
    /// (#3188): the row after one [`Cut::Apart`] is cut too.
    pub(crate) cut: Cut,
}

impl<K> BatchRow<K> {
    /// Whether the row may be asked for all it reads in one request, on a
    /// device that takes `most` properties of a row.
    fn is_whole(&self, most: usize) -> bool {
        self.wanted.len() <= most && self.cut != Cut::Apart
    }
}

impl<K: Copy> BatchRow<K> {
    /// The row, which only rides, leaves the batch that failed with `error`.
    fn refused(&self, error: Error) -> Rider<K> {
        Rider {
            key: self.key,
            error,
            blamed: false,
        }
    }
}

/// When an answer came, by the wall clock too.
pub(crate) type When = (Instant, SystemTime);

/// Now.
pub(crate) fn when() -> When {
    (Instant::now(), SystemTime::now())
}

/// A row the device's ReadPropertyMultiple answer left out: it holds
/// nothing for any of the properties the row reads, or nothing that can be
/// told to be theirs ([`matching`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Missing;

/// A row that only rides in a batch, and left as the device failed that as
/// a whole.
#[derive(Debug)]
pub(crate) struct Rider<K> {
    pub(crate) key: K,
    /// The error the batch failed with.
    pub(crate) error: Error,
    /// The row is why: asked again without it, by another
    /// ReadPropertyMultiple, the same batch was answered. Otherwise nothing
    /// says so: one of the others may be why, or the device may lack the
    /// service.
    pub(crate) blamed: bool,
}

/// What a batch read.
#[derive(Debug)]
pub(crate) struct Batched<K> {
    /// The rows read, in the order asked for, each its properties as read
    /// or [`Missing`]. A row's entries line up with its
    /// [`BatchRow::wanted`]: one a reference, in order, a property the
    /// device's answer holds nothing for being [`PropertyError::NoValue`],
    /// so a caller pairs the two by position and needs no index here. Only
    /// a row read property by property has fewer: the first
    /// [`BatchRow::one_by_one`] of them, or those read before it was cut
    /// short (`partial`). The rows after these weren't read: see `stopped`.
    pub(crate) rows: Vec<(K, Result<Vec<RawRow>, Missing>)>,
    /// The device refused RPM during this read.
    pub(crate) refused_rpm: bool,
    /// The device stopped answering, or the client's own failure ended the
    /// read after some rows: the rows after `rows` weren't read.
    pub(crate) stopped: Option<Error>,
    /// The last of `rows` was read property by property when the device
    /// stopped answering, so it holds only the properties read before.
    pub(crate) partial: bool,
    /// The device couldn't send a batch's answer for its size, so that
    /// batch was asked again a row at a time: a caller with more to read
    /// asks for fewer rows a call.
    pub(crate) too_large: bool,
    /// The caller's stop flag went up while a row was read property by
    /// property: the rows after `rows` weren't read, and the last of `rows`
    /// may be `partial`.
    pub(crate) cancelled: bool,
    /// The rows that only ride with others and were in a batch that the
    /// device failed, in the order they left it: the others were asked again
    /// without each, whatever came of that (#2603), and the caller says when
    /// it may ride again (#2833).
    pub(crate) riders_refused: Vec<Rider<K>>,
    /// The device answered, but the proof the read carries didn't hold
    /// ([`proof`]), which ended the read: the rows after `rows` weren't
    /// read, or not with a proof.
    pub(crate) unproven: Option<Unproven>,
    /// The largest batch answered, in properties, its riders aside; 0 when
    /// none was.
    pub(crate) answered: usize,
    /// The rows of each ReadPropertyMultiple answered, by their places in
    /// the read: those asked for together.
    pub(crate) together: Vec<Range<usize>>,
    /// When the last value came of a read that carries a proof, which may go
    /// for longer: by ReadProperty the proof follows. `None` for any other,
    /// which is over with its last answer.
    pub(crate) came: Option<When>,
    /// The request that went unanswered, when that ended the read.
    unanswered: Option<Unanswered>,
    /// The rows of `rows` that no proof came with or after yet, of a read
    /// that carries one: none once the caller has it.
    open: Option<Open>,
    /// Some rows were read by ReadPropertyMultiple.
    by_rpm: bool,
    /// Some rows were read by ReadProperty.
    by_rp: bool,
}

/// A request the device left unanswered: for these rows of the read.
#[derive(Debug, Clone, Copy)]
struct Unanswered {
    /// The first row it asked for, its place in the read.
    from: usize,
    /// How many rows it asked for, the riders included; 0 when it asked for
    /// the read's proof alone, for the rows from `from` on.
    rows: usize,
    /// A ReadPropertyMultiple; a ReadProperty of the row otherwise.
    rpm: bool,
}

/// What a batch read, by row.
type Read<K> = Vec<(K, Result<Vec<RawRow>, Missing>)>;

impl<K> Batched<K> {
    /// Nothing read yet.
    fn none() -> Self {
        Self {
            rows: Vec::new(),
            refused_rpm: false,
            stopped: None,
            partial: false,
            too_large: false,
            cancelled: false,
            riders_refused: Vec::new(),
            unproven: None,
            answered: 0,
            together: Vec::new(),
            came: None,
            unanswered: None,
            open: None,
            by_rpm: false,
            by_rp: false,
        }
    }

    /// The rows of the request that went unanswered, by their places in the
    /// read, when that ended it, and whether it was a ReadPropertyMultiple.
    pub(crate) fn unanswered(&self) -> Option<(Range<usize>, bool)> {
        let unanswered = self.unanswered.as_ref()?;
        let rows = unanswered.from..unanswered.from + unanswered.rows;
        Some((rows, unanswered.rpm))
    }

    /// How the rows were read; `None` when none was.
    pub(crate) fn via(&self) -> Option<ReadVia> {
        match (self.by_rpm, self.by_rp) {
            (true, true) => Some(ReadVia::Mixed),
            (true, false) => Some(ReadVia::Rpm),
            (false, true) => Some(ReadVia::Rp),
            (false, false) => None,
        }
    }
}

/// Read every row in `rows` of the device at `device`, by RPM while `rpm`
/// holds.
///
/// # Errors
///
/// A routed address the discovery table holds no router for has no path
/// ([`Error::UnknownDevice`]); nothing is sent. A request that fails by
/// the client's or the link's own doing ([`failed_locally`], #2610) before
/// any row was read fails the read with that error; once rows were read
/// it ends the read as a device going quiet does, with those rows and the
/// error in [`Batched::stopped`]. It is never a row's own error.
pub(crate) async fn read<K: Copy, T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    limits: &RequestLimits,
    device: &DeviceAddress,
    rows: &[BatchRow<K>],
    rpm: bool,
) -> Result<Batched<K>, Error> {
    read_until(client, limits, device, rows, rpm, &super::NEVER_STOPPED).await
}

/// [`read`], ending before the next ReadProperty of a row read property
/// by property once `stop` is set ([`Batched::cancelled`]): a batch that
/// falls back to ReadProperty can be a hundred requests.
///
/// # Errors
///
/// As [`read`].
pub(crate) async fn read_until<K: Copy, T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    limits: &RequestLimits,
    device: &DeviceAddress,
    rows: &[BatchRow<K>],
    rpm: bool,
    stop: &AtomicBool,
) -> Result<Batched<K>, Error> {
    let path = &path_to(client, device).await?;
    let to = To {
        device,
        path,
        proof: None,
    };
    read_within(client, (limits, None), to, Room::default(), rows, rpm, stop).await
}

/// How the requests of a read go: within these limits, and, for a watch
/// hub's, with as many attempts, which its device's [`Tries`] learn from. A
/// read of no hub's has the client's own, and nothing is learnt.
type Sending<'a> = (&'a RequestLimits, Option<(&'a Tries, Attempts)>);

/// Where the requests of a read go.
#[derive(Debug, Clone, Copy)]
struct To<'a> {
    device: &'a DeviceAddress,
    path: &'a Station,
    /// What proves that the device there is the one the rows are read of:
    /// no row is given without it.
    proof: Option<Proof>,
}

/// [`read_until`] over the path of `to` and with its proof, if it has one,
/// in batches within the device's `room`. If the read ended with a request
/// unanswered, its last rows may be open still ([`Batched::is_open`]).
///
/// # Errors
///
/// As [`read`], the way there being known.
async fn read_within<K: Copy, T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    sending: Sending<'_>,
    to: To<'_>,
    room: Room,
    rows: &[BatchRow<K>],
    mut rpm: bool,
    stop: &AtomicBool,
) -> Result<Batched<K>, Error> {
    let device = to.device;
    let started_rpm = rpm;
    let proves = to.proof.is_some();
    // The proof held in this read already.
    let mut held = !proves;
    let mut read = Batched::none();
    read.rows.reserve(rows.len());
    let mut batches: VecDeque<&[BatchRow<K>]> = batches(rows, room).collect();
    // The batch that goes next failed with one more rider and goes without.
    let mut stripped = false;
    'batches: while let Some(batch) = batches.pop_front() {
        // Where the batch starts in `rows`: the batches left hold the rest.
        let left = batch.len() + batches.iter().map(|batch| batch.len()).sum::<usize>();
        let from = rows.len() - left;
        // A row alone in its batch may still ask for more than there is
        // room for in one request.
        let fits = batch
            .iter()
            .all(|row| row.one_by_one == 0 || row.is_whole(room.row));
        let again = std::mem::take(&mut stripped);
        if rpm && fits {
            let told = proof::batch(client, sending, to, batch, origin_of(batch)).await;
            // It held in the answer, or alone after the device failed the
            // batch as a whole.
            let proven = match &told {
                Ok(told) => matches!(told, Told::Rows(_)),
                Err(error) => !unreachable(error) && !failed_locally(error),
            };
            if proven {
                held = true;
                read.holds();
            }
            match told {
                Ok(Told::Rows(rows)) => {
                    read.came = proves.then(when);
                    read.by_rpm = true;
                    if let Some(rider) = read.riders_refused.last_mut().filter(|_| again) {
                        rider.blamed = true;
                    }
                    read.answered = read.answered.max(size(batch));
                    read.together.push(from..from + batch.len());
                    read.rows.extend(rows);
                    continue;
                }
                Ok(Told::Unproven(unproven)) => {
                    read.fails(unproven);
                    break;
                }
                Ok(Told::ProofLost(error)) => {
                    read.proof_lost(from, error);
                    break;
                }
                Err(error) if unreachable(&error) => {
                    read.unanswered = Some(Unanswered {
                        from,
                        rows: batch.len(),
                        rpm: true,
                    });
                    read.stopped = Some(error);
                    break;
                }
                // The client's own failure: the next would fail the same
                // way. With nothing read the read fails; after that it ends
                // with what it has, as for a device gone quiet.
                Err(error) if failed_locally(&error) => {
                    read.cut_off(error)?;
                    break;
                }
                // The first rider may be why: asked again without it, so
                // none ever costs the device's RPM.
                Err(error)
                    if riding(batch) > 0
                        && (batch[0].cut == Cut::Loose
                            || !matches!(rpm_failure(&error), RpmFailure::TooLarge)) =>
                {
                    read.riders_refused.push(batch[0].refused(error));
                    stripped = true;
                    batches.push_front(&batch[1..]);
                    continue;
                }
                Err(error) => match rpm_failure(&error) {
                    RpmFailure::Refused => {
                        tracing::info!(
                            "device {device} refused ReadPropertyMultiple ({error}); reading one property at a time"
                        );
                        rpm = false;
                    }
                    // Riders don't count: they stay with the first row, and
                    // one row with them is read as one row alone would be.
                    RpmFailure::TooLarge if batch.len() - riding(batch) > 1 => {
                        tracing::debug!(
                            "device {device}: batch answer too large ({error}); reading it a row at a time"
                        );
                        read.too_large = true;
                        let first = riding(batch);
                        for at in (first + 1..batch.len()).rev() {
                            batches.push_front(&batch[at..=at]);
                        }
                        batches.push_front(&batch[..=first]);
                        continue;
                    }
                    RpmFailure::TooLarge | RpmFailure::Other => {
                        tracing::debug!(
                            "device {device}: batch read failed ({error}); reading it one property at a time"
                        );
                        // One row with a rider was too large: that may be why.
                        if riding(batch) > 0 {
                            read.riders_refused.push(batch[0].refused(error));
                        }
                    }
                },
            }
        }
        for (at, row) in batch.iter().enumerate() {
            let count = match row.one_by_one {
                alone if fits || alone == 0 => alone,
                _ => row.wanted.len(),
            };
            if !held && count > 0 {
                let proved = proof::prove(client, sending, to, row.origin).await;
                if !read.goes_on(proved, from + at)? {
                    break 'batches;
                }
                held = true;
            }
            let came = &mut read.came;
            let (rows, end) = one_by_one(client, sending, to, (row, count), stop, came).await;
            let some = !rows.is_empty();
            if some {
                read.by_rp = true;
                read.opens(from + at, proves);
                read.rows.push((row.key, Ok(rows)));
            }
            match end {
                None => {}
                // Some of this row's properties, never all: it stopped on one.
                Some(End::Silent(error)) => {
                    read.unanswered = Some(Unanswered {
                        from: from + at,
                        rows: 1,
                        rpm: false,
                    });
                    read.partial = some;
                    read.stopped = Some(error);
                    break 'batches;
                }
                Some(End::Failed(error)) => {
                    read.partial = some;
                    read.cut_off(error)?;
                    break 'batches;
                }
                Some(End::Cancelled) => {
                    read.partial = some;
                    read.cancelled = true;
                    break 'batches;
                }
            }
        }
    }
    read.refused_rpm = started_rpm && !rpm;
    if read.stopped.is_none() && read.is_open() {
        let origin = rows.last().and_then(|row| row.origin);
        let proved = proof::prove(client, sending, to, origin).await;
        read.goes_on(proved, rows.len())?;
    }
    Ok(read.settled())
}

/// `rows` in batches of at most [`MAX_BATCH`] rows and [`Room::batch`]
/// properties, and where the rows are [`Cut`]; a row asking for more is a
/// batch of its own. Rows that only ride with others
/// ([`BatchRow::one_by_one`] 0) count toward neither, join the batch they
/// start, and left over at the end make no batch.
fn batches<K>(rows: &[BatchRow<K>], room: Room) -> impl Iterator<Item = &[BatchRow<K>]> {
    let mut start = 0;
    std::iter::from_fn(move || {
        if rows[start..].iter().all(|row| row.one_by_one == 0) {
            return None;
        }
        let mut end = start + riding(&rows[start..]);
        let (mut real, mut properties) = (0, 0);
        while end < rows.len() && real < MAX_BATCH {
            let more = rows[end].wanted.len();
            if real > 0 && (rows[end].cut != Cut::No || properties + more > room.batch) {
                break;
            }
            properties += more;
            real += 1;
            end += 1;
        }
        let batch = &rows[start..end];
        start = end;
        Some(batch)
    })
}

/// How many rows that only ride with others ([`BatchRow::one_by_one`] 0)
/// `batch` starts with.
fn riding<K>(batch: &[BatchRow<K>]) -> usize {
    batch.iter().take_while(|row| row.one_by_one == 0).count()
}

/// How many of `rows`, from the first, go in one request within `room`: none
/// if the first of them is read property by property.
pub(crate) fn joined<K>(rows: &[BatchRow<K>], room: Room) -> usize {
    let whole = |batch: &&[BatchRow<K>]| batch.iter().all(|row| row.is_whole(room.row));
    batches(rows, room)
        .next()
        .filter(whole)
        .map_or(0, <[_]>::len)
}

/// The largest batch `rows` make within `room`, and its size in properties:
/// none of a row [`Cut::Apart`].
pub(crate) fn largest<K>(rows: &[BatchRow<K>], room: Room) -> Option<(&[BatchRow<K>], usize)> {
    let asked = |batch: &&[BatchRow<K>]| batch.iter().all(|row| row.cut != Cut::Apart);
    let sized = batches(rows, room).filter(asked);
    let sized = sized.map(|batch| (batch, size(batch)));
    sized.max_by_key(|(_, size)| *size)
}

/// The properties `batch` asks for, its riders' aside.
fn size<K>(batch: &[BatchRow<K>]) -> usize {
    let real = batch.iter().filter(|row| row.one_by_one > 0);
    real.map(|row| row.wanted.len()).sum()
}

/// The origin every row of `batch` names, riders aside ([`BatchRow::origin`]).
fn origin_of<K>(batch: &[BatchRow<K>]) -> Option<Origin> {
    let mut real = batch.iter().filter(|row| row.one_by_one > 0);
    let first = real.next()?.origin?;
    real.all(|row| row.origin == Some(first)).then_some(first)
}

/// Send `request`, a read of the device at `device` recorded as made by
/// `origin`, in a turn of its own ([`in_turns`]).
async fn send<R, F: Future<Output = Result<R, Error>>>(
    (limits, tries): Sending<'_>,
    device: &DeviceAddress,
    origin: Option<Origin>,
    request: impl Fn() -> F,
) -> Result<R, Error> {
    // Made where it is awaited: one the block was given, it would hold twice.
    let request = &request;
    let sent = in_turns(limits, device, || async move {
        match origin {
            Some(origin) => with_origin(origin, request()).await,
            None => request().await,
        }
    });
    match tries {
        Some((tries, attempts)) => tries.send(attempts, sent).await,
        None => sent.await,
    }
}

/// Why a row read property by property ended before its last property.
enum End {
    /// The device stopped answering.
    Silent(Error),
    /// The client's own failure of the request
    /// ([`failed_locally`]): the next would fail the same way.
    Failed(Error),
    /// The caller's stop flag went up.
    Cancelled,
}

/// The first `count` properties of `row` by ReadProperty each: those read
/// before the device stopped answering or `stop` was set, and which of the
/// two ended it. `came` is when the last did ([`Batched::came`]).
async fn one_by_one<K, T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    sending: Sending<'_>,
    to: To<'_>,
    (row, count): (&BatchRow<K>, usize),
    stop: &AtomicBool,
    came: &mut Option<When>,
) -> (Vec<RawRow>, Option<End>) {
    let mut rows = Vec::with_capacity(count);
    for &(property, index) in row.wanted.iter().take(count) {
        if stop.load(Ordering::Relaxed) {
            return (rows, Some(End::Cancelled));
        }
        if let Some(value) = to.proof_value(row.object, (property, index)) {
            // It came with the proof before.
            *came = Some(when());
            rows.push((property, Ok(value)));
            continue;
        }
        let request = || {
            contact::goes_by(to.device, to.path);
            client.read_property(to.path, row.object, property, index)
        };
        let read = send(sending, to.device, row.origin, request).await;
        let value = match read {
            // The client's owned value becomes the row's without a copy.
            Ok(ack) => Ok(Bytes::from(ack.property_value)),
            Err(error) if unreachable(&error) => return (rows, Some(End::Silent(error))),
            Err(error) if failed_locally(&error) => return (rows, Some(End::Failed(error))),
            Err(error) => Err(PropertyError::from(error)),
        };
        rows.push((property, value));
        if to.proof.is_some() {
            *came = Some(when());
        }
    }
    (rows, None)
}

/// One ReadPropertyMultiple for `batch`, one access specification per row
/// after the proof's, if `to` has one, and recorded as made by `origin`: the
/// rows, and whether the proof held in the same answer.
async fn rpm_batch<K: Copy, T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    sending: Sending<'_>,
    to: To<'_>,
    batch: &[BatchRow<K>],
    origin: Option<Origin>,
) -> Result<(Proved, Read<K>), Error> {
    let request = || {
        contact::goes_by(to.device, to.path);
        client.read_property_multiple(to.path, specifications(to.proof, batch))
    };
    let ack = send(sending, to.device, origin, request).await?;
    let results = ack.list_of_read_access_results;
    Ok(matching::matched(to.proof, batch, results))
}

/// What a ReadPropertyMultiple for `batch` asks for: `proof` first, which no
/// row asks for again.
fn specifications<K>(proof: Option<Proof>, batch: &[BatchRow<K>]) -> Vec<ReadAccessSpecification> {
    let rows = batch.iter().filter_map(|row| {
        let own = |asked: &&Asked| !proof.is_some_and(|proof| proof.reads(row.object, **asked));
        let references: Vec<_> = row
            .wanted
            .iter()
            .filter(own)
            .map(
                |&(property_identifier, property_array_index)| PropertyReference {
                    property_identifier,
                    property_array_index,
                },
            )
            .collect();
        (!references.is_empty()).then_some(ReadAccessSpecification {
            object_identifier: row.object,
            list_of_property_references: references,
        })
    });
    proof
        .map(Proof::specification)
        .into_iter()
        .chain(rows)
        .collect()
}

#[cfg(test)]
mod riders_tests;

#[cfg(test)]
mod tests {
    use bacnet_types::enums::ObjectType;

    use super::*;

    fn row(key: usize, properties: usize) -> BatchRow<usize> {
        BatchRow {
            key,
            object: ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 1).unwrap(),
            wanted: vec![(PropertyIdentifier::PRESENT_VALUE, None); properties],
            one_by_one: 1,
            origin: None,
            cut: Cut::No,
        }
    }

    fn sizes(rows: &[BatchRow<usize>]) -> Vec<usize> {
        batches(rows, Room::default()).map(<[_]>::len).collect()
    }

    /// Two-property rows go sixteen to a batch; ten-property rows three;
    /// a row past the property cap goes alone.
    #[test]
    fn batches_end_at_sixteen_rows_or_thirty_two_properties() {
        let small: Vec<_> = (0..40).map(|k| row(k, 2)).collect();
        assert_eq!(sizes(&small), [16, 16, 8]);
        let points: Vec<_> = (0..7).map(|k| row(k, 10)).collect();
        assert_eq!(sizes(&points), [3, 3, 1]);
        let wide = [row(0, 40), row(1, 2), row(2, 40)];
        assert_eq!(sizes(&wide), [1, 1, 1]);
        assert!(sizes(&[]).is_empty());
    }

    /// A batch ends before a row that is cut, however much room it has, and
    /// a row asked for apart is no largest batch.
    #[test]
    fn batches_end_where_a_row_is_cut() {
        let mut rows: Vec<_> = (0..12).map(|k| row(k, 2)).collect();
        rows[4].cut = Cut::Before;
        rows[8].cut = Cut::Apart;
        rows[9].cut = Cut::Before;
        assert_eq!(sizes(&rows), [4, 4, 1, 3]);
        let one = &rows[8..9];
        assert_eq!(largest(one, Room::default()).map(|(_, size)| size), None);
        assert!(one[0].wanted.len() <= 2 && !one[0].is_whole(2));
    }
}
