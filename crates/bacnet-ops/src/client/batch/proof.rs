//! The proof that the device at an address is the one of a given instance
//! (#3234), which a read may carry: the Object_Identifier of that instance's
//! own Device object, answered with that same identifier.
//!
//! **No value without it.** A read that carries a proof gives only the rows
//! that came with one that held:
//!
//! - Every ReadPropertyMultiple for rows has the proof as its first access
//!   specification: each batch, each part of one split as too large, and a
//!   row asked alone. It is no row of the read, so nothing can leave it out,
//!   it moves no row's place, and it counts toward no limit of a batch.
//! - A ReadProperty can't carry it. Rows read so are *open* until the proof
//!   holds in an answer after them, and one held in the same read before
//!   the first of them. That may be the proof of a ReadPropertyMultiple; if
//!   none comes the proof is asked alone, before and after. The first one
//!   asked for alone after them decides: left unanswered, with the attempts
//!   any request of the read has, it drops them, and a later one that holds
//!   brings none back.
//! - A batch that the device fails as a whole may have failed for the
//!   proof's sake, by a device without that Device object. So the proof is
//!   asked alone before anything else is made of the failure: only once it
//!   holds is the service refused, or the answer too large.
//!
//! **It doesn't hold.** The read ends there, and [`Batched::unproven`] says
//! why ([`Unproven`]). The rows after [`Batched::rows`] were not read, or
//! read without a proof and dropped. If another device answered, no row is
//! given at all, and nothing the read learnt of the device's service or
//! sizes: it was learnt of a device that isn't there any more. The proof
//! asked alone and left unanswered is a silent device
//! ([`Batched::stopped`]); a read that goes on past that
//! ([`isolate`](super::isolate)) has the proof for its probe, which tells
//! that the device is there and which it is.
//!
//! **A row that reads the same.** A row may read what the proof reads. It
//! isn't asked for twice, as two equal references need two elements
//! ([`matching`](super::matching)): the proof's answer is the row's too.
//!
//! By ReadProperty, a device exchanged and exchanged back between the two
//! proofs isn't seen.

use bacnet_client::client::BACnetClient;
use bacnet_client::client::outcome::Origin;
use bacnet_encoding::primitives::encode_app_object_id;
use bacnet_transport::port::TransportPort;
use bacnet_types::constructed::{PropertyReference, ReadAccessSpecification};
use bacnet_types::enums::{ErrorCode, ObjectType, PropertyIdentifier};
use bacnet_types::error::Error;
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use bytes::{Bytes, BytesMut};

use super::isolate::{Ask, Goes, Probes, Question};
use super::{Asked, BatchRow, Batched, Read, Sending, To, Unanswered, contact, rpm_batch, send};
use crate::client::tries::Tries;
use crate::client::{failed_locally, unreachable};
use crate::format::{PropertyError, decode_all};

/// What the proof reads.
const READS: Asked = (PropertyIdentifier::OBJECT_IDENTIFIER, None);

/// The proof that a device is the one of an instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Proof {
    /// The instance's Device object.
    device: ObjectIdentifier,
}

/// Why a proof didn't hold though the device answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unproven {
    /// Another device is there: it has no such Device object, or answered
    /// with another identifier.
    Refuted,
    /// The answer says neither: another error, no identifier, or nothing
    /// for the proof.
    Unclear,
}

/// Whether a proof held.
pub(super) type Proved = Result<(), Unproven>;

/// What the device answered to a batch.
#[derive(Debug)]
pub(crate) enum Told<K> {
    /// The rows, with the proof if the batch carried one.
    Rows(Read<K>),
    /// The proof didn't hold, in the batch's answer or asked alone after the
    /// device failed the batch as a whole.
    Unproven(Unproven),
    /// The device failed the batch as a whole and then left the proof, asked
    /// alone, unanswered.
    ProofLost(Error),
}

impl Proof {
    /// The proof of device `instance`; none of the wildcard instance, which
    /// every device answers for, nor of a number that is no instance.
    pub(crate) fn of(instance: u32) -> Option<Self> {
        let device = ObjectIdentifier::new_addressable(ObjectType::DEVICE, instance).ok()?;
        Some(Self { device })
    }

    /// Whether `asked` of `object` is what the proof reads.
    pub(super) fn reads(self, object: ObjectIdentifier, asked: Asked) -> bool {
        object == self.device && asked == READS
    }

    /// The proof as a reference to an object's property.
    pub(super) fn reference(self) -> (ObjectIdentifier, Asked) {
        (self.device, READS)
    }

    /// The proof as an access specification.
    pub(super) fn specification(self) -> ReadAccessSpecification {
        let (property_identifier, property_array_index) = READS;
        ReadAccessSpecification {
            object_identifier: self.device,
            list_of_property_references: vec![PropertyReference {
                property_identifier,
                property_array_index,
            }],
        }
    }

    /// The proof as an ask by itself, named `key`.
    pub(crate) fn ask<K>(self, key: K) -> Ask<K> {
        Ask {
            key,
            object: self.device,
            property: READS,
        }
    }

    /// The proof as the only probe of a device whose requests have to be
    /// sent as often as `tries` say, `count` times at most and named `key`;
    /// the last with every attempt the client's settings allow if `in_full`.
    pub(crate) fn probes<K>(self, key: K, count: usize, in_full: bool, tries: Tries) -> Probes<K> {
        Probes {
            question: Some(Question {
                ask: self.ask(key),
                goes: Goes::First,
            }),
            targets: Vec::new(),
            doubtful: Vec::new(),
            count,
            in_full,
            unheard: Vec::new(),
            tries,
        }
    }

    /// The value of a proof that held.
    pub(super) fn value(self) -> Bytes {
        let mut value = BytesMut::new();
        encode_app_object_id(&mut value, &self.device);
        value.freeze()
    }

    /// Whether the proof holds in `answer`, the device's to what it reads.
    pub(super) fn judge(self, answer: &Result<Bytes, PropertyError>) -> Proved {
        match answer {
            Ok(value) => match decode_all(value).as_deref() {
                Some([PropertyValue::ObjectIdentifier(device)]) if *device == self.device => Ok(()),
                Some([PropertyValue::ObjectIdentifier(_)]) => Err(Unproven::Refuted),
                _ => Err(Unproven::Unclear),
            },
            Err(error) => match error.class_code() {
                Some((_, code)) if code == ErrorCode::UNKNOWN_OBJECT => Err(Unproven::Refuted),
                _ => Err(Unproven::Unclear),
            },
        }
    }
}

impl To<'_> {
    /// Whether `answer`, the device's to the proof these requests carry,
    /// holds it; it does if they carry none.
    pub(super) fn judge(&self, answer: &Result<Bytes, PropertyError>) -> Proved {
        self.proof.map_or(Ok(()), |proof| proof.judge(answer))
    }

    /// The value a row's reference to `asked` of `object` has from the proof
    /// these requests carry, if that reads the same.
    pub(super) fn proof_value(&self, object: ObjectIdentifier, asked: Asked) -> Option<Bytes> {
        let proof = self.proof.filter(|proof| proof.reads(object, asked))?;
        Some(proof.value())
    }
}

/// Ask for the proof of `to` alone, by one ReadProperty recorded as made by
/// `origin`: whether it held. It does where there is none to ask for.
///
/// # Errors
///
/// The device's silence, or the client's own failure.
pub(super) async fn prove<T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    sending: Sending<'_>,
    to: To<'_>,
    origin: Option<Origin>,
) -> Result<Proved, Error> {
    let Some(proof) = to.proof else {
        return Ok(Ok(()));
    };
    let (object, (property, index)) = proof.reference();
    let request = || {
        contact::goes_by(to.device, to.path);
        client.read_property(to.path, object, property, index)
    };
    let answer = match send(sending, to.device, origin, request).await {
        Ok(ack) => Ok(Bytes::from(ack.property_value)),
        Err(error) if unreachable(&error) || failed_locally(&error) => return Err(error),
        Err(error) => Err(PropertyError::from(error)),
    };
    Ok(proof.judge(&answer))
}

/// One ReadPropertyMultiple for `batch`, with the proof of `to` if it has
/// one. If the device fails it as a whole that proof is asked alone: a
/// failure given back as an error is the batch's own then, as the proof held
/// after it.
///
/// # Errors
///
/// The device's failure of the batch, its silence, or the client's own
/// failure of a request.
pub(super) async fn batch<K: Copy, T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    sending: Sending<'_>,
    to: To<'_>,
    batch: &[BatchRow<K>],
    origin: Option<Origin>,
) -> Result<Told<K>, Error> {
    let failure = match rpm_batch(client, sending, to, batch, origin).await {
        Ok((Ok(()), rows)) => return Ok(Told::Rows(rows)),
        Ok((Err(unproven), _)) => return Ok(Told::Unproven(unproven)),
        Err(error) => error,
    };
    if to.proof.is_none() || unreachable(&failure) || failed_locally(&failure) {
        return Err(failure);
    }
    match prove(client, sending, to, origin).await {
        Ok(Ok(())) => Err(failure),
        Ok(Err(unproven)) => Ok(Told::Unproven(unproven)),
        Err(error) if unreachable(&error) => Ok(Told::ProofLost(error)),
        Err(error) => Err(error),
    }
}

/// The rows read one property at a time since the proof last held.
#[derive(Debug, Clone, Copy)]
pub(super) struct Open {
    /// The first of them, its place in [`Batched::rows`].
    pub(super) row: usize,
    /// The same row's place in the read, for one that gives up there
    /// ([`Batched::gives_up`]).
    pub(super) place: usize,
}

impl<K> Batched<K> {
    /// The next row is read one property at a time, that at `place` in the
    /// read, `with_proof` if the read carries one: it is open from here.
    pub(super) fn opens(&mut self, place: usize, with_proof: bool) {
        if with_proof {
            let row = self.rows.len();
            self.open.get_or_insert(Open { row, place });
        }
    }

    /// The proof held: every row so far counts.
    pub(super) fn holds(&mut self) {
        self.open = None;
    }

    /// Whether some rows were read one property at a time since the proof
    /// last held.
    pub(super) fn is_open(&self) -> bool {
        self.open.is_some_and(|open| open.row < self.rows.len())
    }

    /// Drop the open rows, as nothing proves them any more: those dropped.
    pub(super) fn drop_open(&mut self) -> Vec<K> {
        let Some(open) = self.open.take() else {
            return Vec::new();
        };
        let dropped = self.rows.split_off(open.row.min(self.rows.len()));
        self.partial &= dropped.is_empty();
        dropped.into_iter().map(|(key, _)| key).collect()
    }

    /// The device answered, and the proof didn't hold: that ends the read.
    pub(super) fn fails(&mut self, unproven: Unproven) {
        self.drop_open();
        self.stopped = None;
        self.unproven = Some(unproven);
    }

    /// The proof asked alone, for the rows from `place` in the read on, went
    /// unanswered with `error`: that ends the read. The open rows are none of
    /// it any more; who takes the read up from here drops them, and says so
    /// ([`gives_up`](Self::gives_up), [`isolate`](super::isolate)).
    pub(super) fn proof_lost(&mut self, place: usize, error: Error) {
        self.unanswered = Some(Unanswered {
            from: place,
            rows: 0,
            rpm: false,
        });
        self.stopped = Some(error);
    }

    /// The client's own failure `error` ended the read, which has what is
    /// proven.
    ///
    /// # Errors
    ///
    /// `error`, with nothing read.
    pub(super) fn cut_off(&mut self, error: Error) -> Result<(), Error> {
        self.drop_open();
        if self.rows.is_empty() {
            return Err(error);
        }
        self.stopped = Some(error);
        Ok(())
    }

    /// What came of asking for the proof alone, for the rows from `place` in
    /// the read on: whether the read goes on.
    ///
    /// # Errors
    ///
    /// The client's own failure, with nothing read.
    pub(super) fn goes_on(
        &mut self,
        proved: Result<Proved, Error>,
        place: usize,
    ) -> Result<bool, Error> {
        match proved {
            Ok(Ok(())) => self.holds(),
            Ok(Err(unproven)) => self.fails(unproven),
            Err(error) if unreachable(&error) => self.proof_lost(place, error),
            Err(error) => self.cut_off(error)?,
        }
        Ok(self.stopped.is_none() && self.unproven.is_none())
    }

    /// The read ended with a request unanswered, and nothing asks further:
    /// the open rows are dropped, and it ended before the first of them.
    pub(super) fn gives_up(&mut self) {
        if let Some(Open { place, .. }) = self.open.filter(|_| self.is_open()) {
            self.unanswered = Some(Unanswered {
                from: place,
                rows: 0,
                rpm: false,
            });
        }
        self.drop_open();
    }

    /// The read as its caller gets it: of a device that turned out to be
    /// another, that and nothing else.
    pub(super) fn settled(self) -> Self {
        match self.unproven {
            Some(Unproven::Refuted) => Self {
                unproven: self.unproven,
                ..Self::none()
            },
            _ => self,
        }
    }
}

#[cfg(test)]
#[path = "proof_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "proof_silence_tests.rs"]
mod silence_tests;
