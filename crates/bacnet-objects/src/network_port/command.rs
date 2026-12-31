//! Command and Command_Validation_Result on a B/IP or B/IPv6 port that
//! takes changes, from claim 24 (#3014).
//!
//! Addendum 135-2020cc has a device with pending changes support
//! VALIDATE_CHANGES on the port (Clause 12.56.14 as amended), Table 12-71
//! has Command present and writable on a port that carries out a command,
//! and Clause 12.56.Y28 has the verdict present with that one. So a port
//! has both rows exactly while one of its rows takes writes that wait for
//! activation, whichever mode or group row that is, and neither below 24.
//!
//! VALIDATE_CHANGES makes the check a ReinitializeDevice makes first
//! ([`NetworkPortObject::check_pending_changes`]) and keeps the verdict:
//! nothing is activated or dropped. DISCARD_CHANGES drops every value that
//! waits, so the rows read what the port works with again. It is the only
//! way back: a write of the old value waits like any other, and one bad
//! combination keeps ReinitializeDevice refused for the whole device. Both
//! end within the write, so Command always reads IDLE and no write finds it
//! busy. Every other value is refused. A BACnet/SC port has its own path
//! (`sc_change`), and shares the refusals.

use alloc::sync::Arc;

use bacnet_types::constructed::BACnetHealth;
use bacnet_types::enums::{ErrorClass, ErrorCode, NetworkPortCommand, PropertyIdentifier as P};
use bacnet_types::error::{Error, RemoteError};
use bacnet_types::primitives::PropertyValue;
use bacnet_types::protocol_revision::ProtocolRevision;

use super::NetworkPortObject;
use super::bip_mode::LiveMode;
use super::sc_change::health_value;
use crate::clock::{ClockReader, stamp_datetime};
use crate::common;

/// The Command values a port with the row carries out.
const CARRIED_OUT: &[NetworkPortCommand] = &[
    NetworkPortCommand::DISCARD_CHANGES,
    NetworkPortCommand::VALIDATE_CHANGES,
];

/// What a port keeps for its Command rows.
#[derive(Default)]
pub(super) struct Commands {
    /// The Device clock, which dates a verdict.
    pub(super) clock: Option<Arc<dyn ClockReader>>,
    /// The verdict of the last VALIDATE_CHANGES since the port was
    /// reserved or published. A DISCARD_CHANGES keeps it.
    pub(super) validation: Option<BACnetHealth>,
}

impl NetworkPortObject {
    /// The Command values this port carries out; none when it has no such
    /// row.
    pub(crate) fn commands(&self) -> &'static [NetworkPortCommand] {
        if self.takes_commands() {
            CARRIED_OUT
        } else {
            &[]
        }
    }

    /// Whether the port serves Command and its verdict: at claim 24 or
    /// later, while a row of its mode or its multicast group takes writes.
    pub(super) fn takes_commands(&self) -> bool {
        self.claimed >= ProtocolRevision::R24
            && (self.activates_changes() || (self.serves_multicast() && self.activates_multicast()))
    }

    /// Read Command or Command_Validation_Result; `None` for another
    /// property, or a port without the rows.
    pub(super) fn read_command(&self, property: P) -> Option<Result<PropertyValue, Error>> {
        match property {
            P::COMMAND if self.takes_commands() => Some(Ok(PropertyValue::Enumerated(
                NetworkPortCommand::IDLE.to_raw(),
            ))),
            P::COMMAND_VALIDATION_RESULT if self.takes_commands() => {
                Some(health_value(self.commands.validation.as_ref()))
            }
            _ => None,
        }
    }

    /// Take a write to Command; `None` for another property, or a port
    /// without the row.
    pub(super) fn write_command(
        &mut self,
        property: P,
        value: &PropertyValue,
    ) -> Option<Result<(), Error>> {
        if property != P::COMMAND || !self.takes_commands() {
            return None;
        }
        let PropertyValue::Enumerated(command) = value else {
            return Some(Err(common::invalid_data_type_error()));
        };
        Some(self.carry_out(NetworkPortCommand::from_raw(*command)))
    }

    /// Carry out `command`, or refuse it. Out of service, a port takes
    /// RESTART_PORT, DISCONNECT and DISCARD_CHANGES at most (Clause
    /// 12.56.7), so VALIDATE_CHANGES waits for service with the rest.
    fn carry_out(&mut self, command: NetworkPortCommand) -> Result<(), Error> {
        use NetworkPortCommand as C;
        match command {
            // Both are taken whether or not changes wait. A command other
            // than these two would be refused with
            // INVALID_VALUE_IN_THIS_STATE while some do, if the port
            // carried any out.
            C::DISCARD_CHANGES => {
                self.discard_changes();
                Ok(())
            }
            C::RESTART_PORT | C::DISCONNECT => Err(self.command_refusal(command)),
            _ if self.out_of_service => Err(common::value_out_of_range_error()),
            C::VALIDATE_CHANGES => {
                self.validate_changes();
                Ok(())
            }
            _ => Err(self.command_refusal(command)),
        }
    }

    /// The answer to a Command value this port doesn't carry out, on any
    /// kind of port, as Clause 12.56.14 (as cc amends it) asks at claim 24.
    /// Claim 27 adds a command and a general answer for unsupported ones
    /// (addenda bx and ci).
    pub(super) fn command_refusal(&self, command: NetworkPortCommand) -> Error {
        use NetworkPortCommand as C;
        let supportable = match command {
            // Commands a port of any network type may have; no link of ours
            // restarts, autonegotiates or makes a key without the device.
            C::DISCARD_CHANGES
            | C::RESTART_AUTONEGOTIATION
            | C::RESTART_PORT
            | C::GENERATE_CSR_FILE => true,
            // An IP port's command; these have no DHCP rows.
            C::RENEW_DHCP => self.ip.is_some(),
            // The clause gives a foreign device that can't renew on command
            // no answer of its own; this is the code's meaning in Clause
            // 18.3. The link renews on its own schedule.
            C::RENEW_FD_REGISTRATION => matches!(self.mode, LiveMode::Foreign(_)),
            // IDLE is what the property reads, not a command; the others
            // are another network type's, or numbers revision 24 gives no
            // meaning, a proprietary one included.
            _ => false,
        };
        if supportable {
            Error::protocol(
                ErrorClass::PROPERTY,
                ErrorCode::OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED,
            )
        } else {
            common::value_out_of_range_error()
        }
    }

    /// Check what waits, changing none of it, and keep the verdict: the
    /// port's own error, which a ReinitializeDevice replaces with
    /// INVALID_CONFIGURATION_DATA. It names no property, since several
    /// values together are often the cause.
    fn validate_changes(&mut self) {
        let result = match self.check_pending_changes() {
            Ok(()) => (ErrorClass::OBJECT, ErrorCode::SUCCESS),
            Err(error) => class_and_code(&error),
        };
        self.commands.validation = Some(BACnetHealth {
            timestamp: stamp_datetime(self.commands.clock.as_deref()),
            result,
            property: None,
            details: None,
        });
    }
}

/// The class and code an Error PDU would carry for `error`: SERVICES /
/// OTHER for one that names none.
fn class_and_code(error: &Error) -> (ErrorClass, ErrorCode) {
    match error {
        Error::Remote(RemoteError::Error { class, code })
        | Error::Structured { class, code, .. } => (*class, *code),
        _ => (ErrorClass::SERVICES, ErrorCode::OTHER),
    }
}
