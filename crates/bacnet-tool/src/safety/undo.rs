//! What a revert reads before it writes (#2968). The slot or property it
//! puts back must still hold what the entry's write left there (or the old
//! value already, which writing again changes nothing). Anything else is
//! someone else's change since: an operator's command in the same slot, or
//! a setpoint changed from another tool. Putting the old value over it
//! would undo their change without a word, so the revert leaves the entry
//! and says why; a fresh write there is confirmed at its own tier.

use std::pin::pin;

use bacnet_client::client::{BACnetClient, Station};
use bacnet_encoding::primitives::encode_property_value;
use bacnet_ops::DeviceAddress;
use bacnet_ops::limits::Turn;
use bacnet_ops::write::commands;
use bacnet_transport::port::TransportPort;
use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::primitives::ObjectIdentifier;
use bytes::BytesMut;

use super::Stored;
use super::desk::CHANGED;
use super::ledger::Entry;

/// Why the revert of `entry` (its object `object`) putting back `undo` may
/// not go: its target, read at `at` in the turn `held`, holds
/// neither what the entry wrote nor `undo`, or couldn't be read. A
/// commandable entry is read as its Priority_Array's slot, the value
/// encoded as a write to it carries it, as the ledger keeps it; another
/// as its property, or its element for an indexed write. `None` when the
/// revert may go.
pub(super) async fn changed<T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    (at, held): (&DeviceAddress, &Turn),
    (entry, object): (&Entry, ObjectIdentifier),
    undo: &Stored,
) -> Option<String> {
    let slot = entry.priority.filter(|_| entry.commandable);
    let (property, index) = match slot {
        Some(_) => (PropertyIdentifier::PRIORITY_ARRAY, None),
        None => (entry.property(), entry.index),
    };
    let station = Station::from(at);
    let read = client.read_property(&station, object, property, index);
    let bytes = match held.send(pin!(read)).await {
        Ok(ack) => ack.property_value,
        Err(error) => {
            return Some(format!(
                "not read first ({error}), so nothing was sent and the entry stays"
            ));
        }
    };
    let now = match slot {
        None => bytes,
        Some(priority) => match in_slot(&bytes, priority) {
            Some(now) => now,
            None => {
                return Some(
                    "its Priority_Array, read first, isn't 16 values, so nothing was sent and \
                     the entry stays"
                        .into(),
                );
            }
        },
    };
    (now != entry.written.bytes && now != undo.bytes).then(|| CHANGED.to_string())
}

/// What slot `priority` of the Priority_Array `priority_array` holds,
/// encoded as a write to the slot carries it (NULL when it is empty).
fn in_slot(priority_array: &[u8], priority: u8) -> Option<Vec<u8>> {
    let slots = commands(priority_array)?;
    let value = slots.get(usize::from(priority.checked_sub(1)?))?;
    let mut buf = BytesMut::new();
    encode_property_value(&mut buf, value).ok()?;
    Some(buf.to_vec())
}

#[cfg(test)]
mod tests {
    use bacnet_types::primitives::PropertyValue;

    use super::*;

    fn encoded(values: &[PropertyValue]) -> Vec<u8> {
        let mut buf = BytesMut::new();
        for value in values {
            encode_property_value(&mut buf, value).unwrap();
        }
        buf.to_vec()
    }

    /// A slot reads as the value a write to it carries: NULL when empty,
    /// the command otherwise; an array that isn't 16 values reads as none.
    #[test]
    fn a_slot_reads_as_the_write_that_put_it_there() {
        let mut slots = vec![PropertyValue::Null; 16];
        slots[11] = PropertyValue::Real(42.5);
        let array = encoded(&slots);
        assert_eq!(
            in_slot(&array, 12),
            Some(encoded(&[PropertyValue::Real(42.5)]))
        );
        assert_eq!(in_slot(&array, 8), Some(super::super::NULL.to_vec()));
        assert_eq!(in_slot(&array, 0), None);
        assert_eq!(in_slot(&array, 17), None);
        assert_eq!(in_slot(&encoded(&slots[..15]), 12), None);
    }
}
