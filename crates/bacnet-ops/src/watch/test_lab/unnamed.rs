//! How the lab device fails the question which instance it is, by the
//! wildcard instance (#2833), and when it had it.

use bacnet_services::rpm::ReadAccessResult;
use bacnet_types::enums::{ErrorClass, ErrorCode, ObjectType};
use tokio::time::Instant;

use super::{READ_PROPERTY, RPM};
use crate::device::test_bus::failure::{Failure, asks_name};

/// The question, as the device answers it.
#[derive(Debug, Default)]
pub(in crate::watch) struct Unnamed {
    /// Asked alone, it fails so.
    pub(in crate::watch) alone: Option<Failure>,
    /// Asked in a ReadPropertyMultiple, the whole request fails so,
    pub(in crate::watch) polls: Option<Failure>,
    /// or its row alone does.
    pub(in crate::watch) row: Option<(ErrorClass, ErrorCode)>,
    /// When the device had it, and whether it was alone.
    asked: Vec<(Instant, bool)>,
}

impl Unnamed {
    /// The device has the request `apdu` of `service`: how it fails it, if
    /// that asks its name and it doesn't take that.
    pub(in crate::watch) fn fails(&mut self, service: u8, apdu: &[u8]) -> Option<Failure> {
        if !asks_name(apdu) || ![READ_PROPERTY, RPM].contains(&service) {
            return None;
        }
        let alone = service == READ_PROPERTY;
        self.asked.push((Instant::now(), alone));
        if alone { self.alone } else { self.polls }
    }

    /// `results` of an answer, the question's failed if the device does so.
    pub(super) fn fail_row(&self, results: &mut [ReadAccessResult]) {
        let Some(error) = self.row else {
            return;
        };
        // The question goes first, and the device answers it as itself.
        let Some(first) = results.first_mut() else {
            return;
        };
        if first.object_identifier.object_type() == ObjectType::DEVICE {
            for element in &mut first.list_of_results {
                (element.property_value, element.error) = (None, Some(error));
            }
        }
    }

    /// When the device had the question at or after `from`: alone, and in
    /// a ReadPropertyMultiple.
    pub(in crate::watch) fn asked(&self, from: Instant) -> (Vec<Instant>, Vec<Instant>) {
        let asked = self.asked.iter().filter(|(at, _)| *at >= from);
        let (alone, polls): (Vec<_>, Vec<_>) = asked.partition(|(_, alone)| *alone);
        let at = |asked: Vec<&(Instant, bool)>| asked.into_iter().map(|(at, _)| *at).collect();
        (at(alone), at(polls))
    }
}
