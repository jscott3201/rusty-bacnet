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
//! [`Device::read_many`]: crate::Device::read_many

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};

use bacnet_client::client::outcome::Origin;
use bacnet_client::client::{BACnetClient, Station};
use bacnet_client::host::with_origin;
use bacnet_transport::port::TransportPort;
use bacnet_types::constructed::{PropertyReference, ReadAccessSpecification};
use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::error::Error;
use bacnet_types::primitives::ObjectIdentifier;
use bytes::Bytes;

use super::{ReadVia, RpmFailure, failed_locally, rpm_failure, unreachable};
use crate::device::{DeviceAddress, path_to};
use crate::format::{PropertyError, RawRow};
use crate::limits::RequestLimits;

mod matching;
pub(crate) use matching::is_element;

/// Rows read by one ReadPropertyMultiple.
pub(crate) const MAX_BATCH: usize = 16;

/// Properties one ReadPropertyMultiple asks for at most, all its rows
/// together: a batch ends at [`MAX_BATCH`] rows or here, whichever comes
/// first, so rows that read many properties make smaller batches.
pub(crate) const MAX_BATCH_PROPERTIES: usize = 32;

/// One row of a batch: what it reads of which object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BatchRow<K> {
    /// The caller's name for the row.
    pub(crate) key: K,
    /// The object read.
    pub(crate) object: ObjectIdentifier,
    /// The properties a ReadPropertyMultiple asks for, each with its array
    /// element if one; the first is the watched one.
    pub(crate) wanted: Vec<(PropertyIdentifier, Option<u32>)>,
    /// How many of `wanted`, from the first, are read one by one by
    /// ReadProperty when RPM isn't used. None for a row that only rides in
    /// a ReadPropertyMultiple with other rows (the watch hub's question of
    /// which device answers, #2603): put first, it joins the first batch
    /// without counting toward its limits and is never asked alone, so it
    /// costs no request of its own; a batch the device fails with it is
    /// asked again without it ([`Batched::riders_refused`]).
    pub(crate) one_by_one: usize,
    /// Who a request reading this row is recorded as made by
    /// ([`with_origin`]): a request whose rows, riders aside, all name one
    /// origin runs under it; any other runs under the caller's own. `None`
    /// names none.
    pub(crate) origin: Option<Origin>,
}

/// A row the device's ReadPropertyMultiple answer left out: it holds
/// nothing for any of the properties the row reads, or nothing that can be
/// told to be theirs ([`matching`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Missing;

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
    /// A batch the device failed with its rows that only ride was asked
    /// again without them, whatever came of that: they aren't put to the
    /// device again (#2603).
    pub(crate) riders_refused: bool,
    /// Some rows were read by ReadPropertyMultiple.
    by_rpm: bool,
    /// Some rows were read by ReadProperty.
    by_rp: bool,
}

impl<K> Batched<K> {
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
    mut rpm: bool,
    stop: &AtomicBool,
) -> Result<Batched<K>, Error> {
    let started_rpm = rpm;
    let path = path_to(client, device).await?;
    let path = &path;
    let mut read = Batched {
        rows: Vec::with_capacity(rows.len()),
        refused_rpm: false,
        stopped: None,
        partial: false,
        too_large: false,
        cancelled: false,
        riders_refused: false,
        by_rpm: false,
        by_rp: false,
    };
    let mut batches: VecDeque<&[BatchRow<K>]> = batches(rows).collect();
    'batches: while let Some(batch) = batches.pop_front() {
        if rpm {
            match rpm_batch(client, limits, (device, path), batch).await {
                Ok(rows) => {
                    read.by_rpm = true;
                    read.rows.extend(rows);
                    continue;
                }
                Err(error) if unreachable(&error) => {
                    read.stopped = Some(error);
                    break;
                }
                // The client's own failure: the next would fail the same
                // way. With nothing read the read fails; after that it ends
                // with what it has, as for a device gone quiet.
                Err(error) if failed_locally(&error) => {
                    if read.rows.is_empty() {
                        return Err(error);
                    }
                    read.stopped = Some(error);
                    break;
                }
                // The riders may be why: asked again without them, so they
                // never cost the device's RPM, and not asked again.
                Err(error)
                    if riding(batch) > 0
                        && !matches!(rpm_failure(&error), RpmFailure::TooLarge) =>
                {
                    read.riders_refused = true;
                    batches.push_front(&batch[riding(batch)..]);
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
                    RpmFailure::TooLarge | RpmFailure::Other => tracing::debug!(
                        "device {device}: batch read failed ({error}); reading it one property at a time"
                    ),
                },
            }
        }
        for row in batch {
            let (rows, end) = one_by_one(client, limits, (device, path), row, stop).await;
            let some = !rows.is_empty();
            if some {
                read.by_rp = true;
                read.rows.push((row.key, Ok(rows)));
            }
            match end {
                None => {}
                // Some of this row's properties, never all: it stopped on one.
                Some(End::Silent(error)) => {
                    read.partial = some;
                    read.stopped = Some(error);
                    break 'batches;
                }
                Some(End::Failed(error)) => {
                    if read.rows.is_empty() {
                        return Err(error);
                    }
                    read.partial = some;
                    read.stopped = Some(error);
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
    Ok(read)
}

/// `rows` in batches of at most [`MAX_BATCH`] rows and
/// [`MAX_BATCH_PROPERTIES`] properties; a row asking for more is a batch of
/// its own. Rows that only ride with others ([`BatchRow::one_by_one`] 0)
/// count toward neither, join the batch they start, and left over at the
/// end make no batch.
fn batches<K>(rows: &[BatchRow<K>]) -> impl Iterator<Item = &[BatchRow<K>]> {
    let mut start = 0;
    std::iter::from_fn(move || {
        if rows[start..].iter().all(|row| row.one_by_one == 0) {
            return None;
        }
        let mut end = start + riding(&rows[start..]);
        let (mut real, mut properties) = (0, 0);
        while end < rows.len() && real < MAX_BATCH {
            let more = rows[end].wanted.len();
            if real > 0 && properties + more > MAX_BATCH_PROPERTIES {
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

/// The origin every row of `batch` names, riders aside ([`BatchRow::origin`]).
fn origin_of<K>(batch: &[BatchRow<K>]) -> Option<Origin> {
    let mut real = batch.iter().filter(|row| row.one_by_one > 0);
    let first = real.next()?.origin?;
    real.all(|row| row.origin == Some(first)).then_some(first)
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

/// `row`'s first [`BatchRow::one_by_one`] properties by ReadProperty each:
/// those read before the device stopped answering or `stop` was set, and
/// which of the two ended it.
async fn one_by_one<K, T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    limits: &RequestLimits,
    (device, path): (&DeviceAddress, &Station),
    row: &BatchRow<K>,
    stop: &AtomicBool,
) -> (Vec<RawRow>, Option<End>) {
    let mut rows = Vec::with_capacity(row.one_by_one);
    for &(property, index) in row.wanted.iter().take(row.one_by_one) {
        if stop.load(Ordering::Relaxed) {
            return (rows, Some(End::Cancelled));
        }
        let turn = match limits.turn(device).await {
            Ok(turn) => turn,
            Err(refused) => return (rows, Some(End::Failed(refused.into()))),
        };
        let request = client.read_property(path, row.object, property, index);
        let read = match row.origin {
            Some(origin) => with_origin(origin, request).await,
            None => request.await,
        };
        drop(turn);
        let value = match read {
            // The client's owned value becomes the row's without a copy.
            Ok(ack) => Ok(Bytes::from(ack.property_value)),
            Err(error) if unreachable(&error) => return (rows, Some(End::Silent(error))),
            Err(error) if failed_locally(&error) => return (rows, Some(End::Failed(error))),
            Err(error) => Err(PropertyError::from(error)),
        };
        rows.push((property, value));
    }
    (rows, None)
}

/// One ReadPropertyMultiple for `batch`, one access specification per row.
async fn rpm_batch<K: Copy, T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    limits: &RequestLimits,
    (device, path): (&DeviceAddress, &Station),
    batch: &[BatchRow<K>],
) -> Result<Vec<(K, Result<Vec<RawRow>, Missing>)>, Error> {
    let specs = batch
        .iter()
        .map(|row| ReadAccessSpecification {
            object_identifier: row.object,
            list_of_property_references: row
                .wanted
                .iter()
                .map(
                    |&(property_identifier, property_array_index)| PropertyReference {
                        property_identifier,
                        property_array_index,
                    },
                )
                .collect(),
        })
        .collect();
    let turn = limits.turn(device).await?;
    let request = client.read_property_multiple(path, specs);
    let ack = match origin_of(batch) {
        Some(origin) => with_origin(origin, request).await,
        None => request.await,
    };
    drop(turn);
    let ack = ack?;
    Ok(matching::matched(batch, ack.list_of_read_access_results))
}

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
        }
    }

    fn sizes(rows: &[BatchRow<usize>]) -> Vec<usize> {
        batches(rows).map(<[_]>::len).collect()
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
}
