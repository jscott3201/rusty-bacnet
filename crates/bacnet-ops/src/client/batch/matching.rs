//! Which element of a ReadPropertyMultiple answer each reference of a batch
//! takes (#3158): a value is given only for the object, property and array
//! index it answers.
//!
//! A device answers every reference, in the order asked (Clause 15.7.2).
//! One that leaves an element out or changes the order must not make one
//! element's value read as another's, so the references to a property of
//! an object, from every row of the batch, are matched with the elements
//! the answer holds for it, from every result for that object: a device
//! may split or join the results of one object without harm.
//!
//! The two are paired by position when there are as many of one as of the
//! other and every element has the array index asked for at its position,
//! or none. Otherwise a reference takes the first element left that has
//! exactly its index (an element without one is the whole property's), and
//! the errors left without an index go, in order, to the indexed references
//! left: an error for a property that is no array carries no index (Clause
//! 15.7.3.2.2.2).
//!
//! A value without an index is the whole property. An indexed reference
//! takes one only when nothing else could have asked for it: the one
//! reference to that property of that object, the one element sent for it,
//! and a single value ([`is_element`]). So of several elements asked for
//! and answered without their indexes each has no value: the order of the
//! answer is not trusted to say which is which (maintainer decision,
//! 2026-12-23).
//!
//! A reference to the Device object of the wildcard instance is answered
//! under the device's own instance. The references that name an instance
//! take theirs first, from the results naming that instance and no other;
//! those of the wildcard take from what is left of any Device object's,
//! whatever the order of the results.
//!
//! The proof a read carries ([`proof`](super::proof), #3234) is a reference
//! like any other, the batch's first. A row's reference to the same was not
//! asked for: it takes no element, and has the proof's value.

use std::collections::{HashMap, VecDeque};

use bacnet_encoding::primitives::decode_application_value;
use bacnet_services::rpm::ReadAccessResult;
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use bytes::Bytes;

use super::proof::{Proof, Proved, Unproven};
use super::{BatchRow, Missing, Read};
use crate::client::read::element_value;
use crate::format::PropertyError;

/// What an element holds: its value, a slice of the answer, or the
/// device's error.
type Held = Result<Bytes, PropertyError>;

/// A reference of the batch.
struct Reference {
    property: PropertyIdentifier,
    index: Option<u32>,
    /// What the element it was given holds.
    takes: Option<Held>,
}

/// An element of the answer.
struct Element {
    object: ObjectIdentifier,
    property: PropertyIdentifier,
    index: Option<u32>,
    /// `None` once a reference took it.
    holds: Option<Held>,
}

impl Element {
    /// Whether the reference to `index`, at whose position it was sent, may
    /// take it; `alone` when nothing else asked for its property and
    /// nothing else was sent for it.
    fn answers(&self, index: Option<u32>, alone: bool) -> bool {
        match (index, self.index, &self.holds) {
            (Some(index), None, Some(Ok(value))) => alone && is_element(index, value),
            (Some(_), None, Some(Err(_))) => true,
            (asked, sent, _) => asked == sent,
        }
    }
}

/// The references to one property of one object and the elements that may
/// answer them, by their places in the batch and in the answer.
#[derive(Default)]
struct Group {
    asked: Vec<usize>,
    sent: Vec<usize>,
}

impl Group {
    /// Whether it is one reference and one element.
    fn is_one_to_one(&self) -> bool {
        self.asked.len() == 1 && self.sent.len() == 1
    }

    /// Give each reference its element, by the module's rules; `alone` as
    /// [`Element::answers`] takes it.
    fn pair(&self, references: &mut [Reference], elements: &mut [Element], alone: bool) {
        let by_position = || self.asked.iter().copied().zip(self.sent.iter().copied());
        let in_order = self.asked.len() == self.sent.len()
            && by_position().all(|(asked, sent)| {
                let sent = elements[sent].index;
                sent.is_none() || sent == references[asked].index
            });
        if in_order {
            for (asked, sent) in by_position() {
                let (reference, element) = (&mut references[asked], &mut elements[sent]);
                if element.answers(reference.index, alone) {
                    reference.takes = element.holds.take();
                }
            }
            return;
        }
        let mut untaken: HashMap<Option<u32>, VecDeque<usize>> = HashMap::new();
        for &sent in &self.sent {
            let index = elements[sent].index;
            untaken.entry(index).or_default().push_back(sent);
        }
        let mut left = Vec::new();
        for &asked in &self.asked {
            let reference = &mut references[asked];
            let first = untaken
                .get_mut(&reference.index)
                .and_then(VecDeque::pop_front);
            match first {
                Some(sent) => reference.takes = elements[sent].holds.take(),
                None if reference.index.is_some() => left.push(asked),
                None => {}
            }
        }
        let mut errors = untaken.remove(&None).unwrap_or_default();
        errors.retain(|&sent| matches!(elements[sent].holds, Some(Err(_))));
        for (asked, sent) in left.into_iter().zip(errors) {
            references[asked].takes = elements[sent].holds.take();
        }
    }
}

/// Whether `proof` holds in `results`, the results of the answer to it and
/// to `batch`, and what each row of that read of them. The proof holds where
/// there is none to give. It doesn't by an element that names another Device
/// object, as another device may answer under its own identifier: that says
/// so, if it gives that one's identifier and no row asked for it. For a
/// row, an entry for each of its references ([`BatchRow::wanted`]), in
/// order, one the answer holds nothing for being
/// [`PropertyError::NoValue`]; or [`Missing`] when the answer holds nothing
/// for any of them. An element no reference took is dropped.
pub(super) fn matched<K: Copy>(
    proof: Option<Proof>,
    batch: &[BatchRow<K>],
    results: Vec<ReadAccessResult>,
) -> (Proved, Read<K>) {
    let mut references = Vec::new();
    // By object and property; the wildcard Device's by property alone.
    let mut named: HashMap<(ObjectIdentifier, PropertyIdentifier), Group> = HashMap::new();
    let mut wildcard: HashMap<PropertyIdentifier, Group> = HashMap::new();
    if let Some(proof) = proof {
        let (device, (property, index)) = proof.reference();
        named.entry((device, property)).or_default().asked.push(0);
        references.push(Reference {
            property,
            index,
            takes: None,
        });
    }
    for row in batch {
        for &(property, index) in &row.wanted {
            if let Some(proof) = proof.filter(|proof| proof.reads(row.object, (property, index))) {
                references.push(Reference {
                    property,
                    index,
                    takes: Some(Ok(proof.value())),
                });
                continue;
            }
            let group = if is_wildcard(row.object) {
                wildcard.entry(property).or_default()
            } else {
                named.entry((row.object, property)).or_default()
            };
            group.asked.push(references.len());
            references.push(Reference {
                property,
                index,
                takes: None,
            });
        }
    }
    let mut elements: Vec<Element> = results
        .into_iter()
        .flat_map(|result| {
            let object = result.object_identifier;
            result
                .list_of_results
                .into_iter()
                .map(move |element| Element {
                    object,
                    property: element.property_identifier,
                    index: element.property_array_index,
                    holds: Some(element_value(element)),
                })
        })
        .collect();
    for (at, element) in elements.iter().enumerate() {
        if let Some(group) = named.get_mut(&(element.object, element.property)) {
            group.sent.push(at);
        }
    }
    for ((object, property), group) in &named {
        // The wildcard's reference may have asked for this one's element.
        let shared = is_device(*object) && wildcard.contains_key(property);
        let alone = group.is_one_to_one() && !shared;
        group.pair(&mut references, &mut elements, alone);
    }
    for (at, element) in elements.iter().enumerate() {
        if element.holds.is_some()
            && is_device(element.object)
            && let Some(group) = wildcard.get_mut(&element.property)
        {
            group.sent.push(at);
        }
    }
    for (property, group) in &wildcard {
        let shared = |&sent: &usize| named.contains_key(&(elements[sent].object, *property));
        let alone = group.is_one_to_one() && !group.sent.iter().any(shared);
        group.pair(&mut references, &mut elements, alone);
    }
    let mut references = references.into_iter();
    let proved = proof.map_or(Ok(()), |proof| {
        if let Some(held) = references.next().and_then(|own| own.takes) {
            return proof.judge(&held);
        }
        // Another device may answer it under its own identifier.
        let (_, (property, index)) = proof.reference();
        let mut left = elements.iter().filter(|element| {
            is_device(element.object) && (element.property, element.index) == (property, index)
        });
        left.find_map(|element| Some(proof.judge_of(element.object, element.holds.as_ref()?)))
            .unwrap_or(Err(Unproven::Unclear))
    });
    let rows = batch
        .iter()
        .map(|row| {
            let mut answered = false;
            let rows = references
                .by_ref()
                .take(row.wanted.len())
                .map(|reference| {
                    answered |= reference.takes.is_some();
                    let value = reference.takes.unwrap_or(Err(PropertyError::NoValue));
                    (reference.property, value)
                })
                .collect();
            (row.key, if answered { Ok(rows) } else { Err(Missing) })
        })
        .collect();
    (proved, rows)
}

/// Whether `value`, which a device sent without an array index, can be
/// element `index` alone: a single value, and for element 0, an array's
/// size, an Unsigned. Without an index a value is the whole property
/// (Clauses 15.7.3.2.2.2 and 21), but some devices leave it out of an
/// element's. The whole of an array of one element looks the same as that
/// element.
pub(crate) fn is_element(index: u32, value: &[u8]) -> bool {
    decode_application_value(value, 0).is_ok_and(|(first, end)| {
        end == value.len() && (index != 0 || matches!(first, PropertyValue::Unsigned(_)))
    })
}

fn is_device(object: ObjectIdentifier) -> bool {
    object.object_type() == ObjectType::DEVICE
}

/// Whether `object` is the Device object by the wildcard instance, which a
/// device answers as its own.
fn is_wildcard(object: ObjectIdentifier) -> bool {
    is_device(object) && object.instance_number() == ObjectIdentifier::WILDCARD_INSTANCE
}

#[cfg(test)]
#[path = "matching_tests.rs"]
mod tests;
