//! The protocol revision a device claims, and what follows from the claim
//! (#2846).
//!
//! A Device states one Protocol_Revision (Clause 12.11.13), and what it
//! declares and serves has to fit that revision: the two bit strings that
//! list its services and object types (Clauses 12.11.14 and 12.11.15, with
//! their Clause 21 productions) are as long as the revision defines them,
//! and it holds no object type or property a later revision introduced.
//! Clause 23 lets a device take a few things from a later revision; object
//! types, properties and services are not among them.
//!
//! [`ProtocolRevision`] is that claim. It can only hold a step of the
//! ladder of revisions this stack supports as a whole,
//! [`ProtocolRevision::LADDER`]; any other number is refused with
//! [`RevisionError::OutsideLadder`]. There is no step below 22
//! (ASHRAE 135-2020): an older peer is a matter for the client's tolerance,
//! not for what a server built on this stack claims.
//!
//! | Step | Adds | Here |
//! |---|---|---|
//! | 22 | 135-2020 | the default |
//! | 23 | Addendum 135-2020cd: one required TLS 1.3 suite, signature and key exchange for BACnet/SC | nothing to declare; the BACnet/SC transport offers all three |
//! | 24 | Addenda 135-2020bv, ca, cc and ce | Color and Color Temperature (types 63 and 64), the Lighting Output trims, the lighting colour links and the Schedule's Write_Every_Scheduled_Action |
//!
//! Everything here is `no_std` and allocation-free, so a firmware Device
//! builds its bit strings with the same code a hosted one does.

use core::fmt;

use crate::data_link::DataLink;
use crate::enums::{ObjectType, PropertyIdentifier, ServiceSupported};
use crate::primitives::ObjectIdentifier;

/// A claimed Protocol_Revision: one step of [`Self::LADDER`].
///
/// ```
/// use bacnet_types::protocol_revision::{ProtocolRevision, RevisionError};
///
/// assert_eq!(ProtocolRevision::default(), ProtocolRevision::R22);
/// assert_eq!(ProtocolRevision::new(24)?, ProtocolRevision::R24);
/// assert_eq!(
///     ProtocolRevision::new(19),
///     Err(RevisionError::OutsideLadder { requested: 19 })
/// );
/// assert!(ProtocolRevision::R22 < ProtocolRevision::R24);
/// # Ok::<(), RevisionError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProtocolRevision(u8);

impl ProtocolRevision {
    /// Revision 22: ASHRAE 135-2020 as published.
    pub const R22: Self = Self(22);
    /// Revision 23: 135-2020 with Addendum cd.
    pub const R23: Self = Self(23);
    /// Revision 24: revision 23 with Addenda bv, ca, cc and ce.
    pub const R24: Self = Self(24);

    /// What a device claims unless it is told otherwise: revision 22.
    pub const DEFAULT: Self = Self::R22;

    /// The highest step of [`Self::LADDER`].
    pub const HIGHEST: Self = Self::R24;

    /// The highest revision a device with a BACnet/SC data link can claim
    /// for now (#2852): from revision 24 the Network Port object of such a
    /// link must take writes to its certificate files and direct-connect
    /// settings, waiting for activation (Addendum 135-2020cc), which this
    /// stack's does not take yet. It serves the port's BACnet/SC rows.
    ///
    /// [`check_data_link`](Self::check_data_link) applies it wherever the
    /// link is known: a server's and an endpoint's own transport at start,
    /// and each port of a router whose application port hosts a device.
    /// The BACnet/SC port object refuses the same claims itself, with the
    /// same error, so a database that holds one refuses them too, on a
    /// device whose link is not BACnet/SC as well.
    pub const HIGHEST_WITH_SECURE_CONNECT: Self = Self::R23;

    /// Every revision a device built on this stack may claim, lowest first.
    pub const LADDER: &'static [Self] = &[Self::R22, Self::R23, Self::R24];

    /// The claim for `revision`, when the ladder has that step.
    pub const fn new(revision: u16) -> Result<Self, RevisionError> {
        let mut step = 0;
        while step < Self::LADDER.len() {
            if Self::LADDER[step].0 as u16 == revision {
                return Ok(Self::LADDER[step]);
            }
            step += 1;
        }
        Err(RevisionError::OutsideLadder {
            requested: revision,
        })
    }

    /// The number the Device's Protocol_Revision reads as.
    pub const fn get(self) -> u16 {
        self.0 as u16
    }

    /// How many bits Protocol_Services_Supported has at this revision: the
    /// length of the `BACnetServicesSupported` production (Clause 21). No
    /// step of the ladder has added a service to the 49 of 135-2020.
    pub const fn services_supported_bits(self) -> usize {
        49
    }

    /// How many bits Protocol_Object_Types_Supported has at this revision:
    /// the length of the `BACnetObjectTypesSupported` production
    /// (Clause 21). 135-2020 ends at Audit Reporter (62); Addendum ca adds
    /// Color and Color Temperature.
    pub const fn object_types_supported_bits(self) -> usize {
        if self.0 >= Self::R24.0 { 65 } else { 63 }
    }

    /// The lowest step of the ladder that takes something `revision`
    /// introduced, or `None` past [`Self::HIGHEST`].
    pub const fn lowest_step_from(revision: u16) -> Option<Self> {
        let mut step = 0;
        while step < Self::LADDER.len() {
            if Self::LADDER[step].0 as u16 >= revision {
                return Some(Self::LADDER[step]);
            }
            step += 1;
        }
        None
    }

    /// The lowest step of the ladder that defines `object_type`, read from
    /// the revision its table entry is marked with
    /// ([`ObjectType::introduced_in`]), or `None` for a standard type no
    /// step defines: an unnamed one, one newer than the ladder, or Network
    /// Security (38), which revision 22 removed. Clause 21 keeps position 38
    /// in both the object-type enumeration and the supported-types string
    /// as a removed entry, so the string keeps its length and that bit is
    /// never set. A proprietary type (128 and up) belongs to its vendor, not
    /// to a revision, so every step takes it.
    pub const fn introducing(object_type: ObjectType) -> Option<Self> {
        let raw = object_type.to_raw();
        if raw >= 128 {
            return Some(Self::R22);
        }
        if raw == ObjectType::NETWORK_SECURITY.to_raw() {
            return None;
        }
        match object_type.introduced_in() {
            Some(revision) => Self::lowest_step_from(revision),
            None => None,
        }
    }

    /// Whether a device claiming this revision may hold an object of
    /// `object_type`.
    pub const fn defines_object_type(self, object_type: ObjectType) -> bool {
        match Self::introducing(object_type) {
            Some(needs) => needs.0 <= self.0,
            None => false,
        }
    }

    /// The lowest step of the ladder that defines the standard property
    /// `property`, or `None` for one that no step defines: a later
    /// revision than [`Self::HIGHEST`] introduced it, so no claim this
    /// stack can make may serve it. This is the one statement of when a
    /// standard property arrived; an object's metadata rows carry no
    /// revision of their own.
    ///
    /// The revision is the one the identifier's table entry is marked with
    /// ([`PropertyIdentifier::introduced_in`]). Every identifier 135-2020
    /// numbers (0 to 507, named or not) is revision 22 without a look-up,
    /// and so is the vendor range (512 to 4194303): a proprietary
    /// identifier belongs to its vendor, not to a revision, so every step
    /// takes it. Above that, an identifier the table doesn't name has no
    /// step. When the ladder grows, a later property becomes servable under
    /// a claim of its revision; until then it can't reach the wire under a
    /// claim that does not define it.
    ///
    /// The look-up is by identifier alone, so it can't express an older
    /// identifier that a later addendum adds to an existing object type.
    /// No stock object has such a row today.
    pub const fn introducing_property(property: PropertyIdentifier) -> Option<Self> {
        match property.to_raw() {
            // 135-2020, and the vendor range.
            0..=507 | 512..=4_194_303 => Some(Self::R22),
            // The later identifiers, by their marks.
            _ => match property.introduced_in() {
                Some(revision) => Self::lowest_step_from(revision),
                None => None,
            },
        }
    }

    /// Whether a device claiming this revision may serve `property`.
    pub const fn defines_property(self, property: PropertyIdentifier) -> bool {
        match Self::introducing_property(property) {
            Some(needs) => needs.0 <= self.0,
            None => false,
        }
    }

    /// Refuse this claim for a device on `link`: past
    /// [`Self::HIGHEST_WITH_SECURE_CONNECT`] on BACnet/SC (#2852). Every
    /// other link takes every step.
    pub const fn check_data_link(self, link: DataLink) -> Result<(), RevisionError> {
        if matches!(link, DataLink::Sc) && self.0 > Self::HIGHEST_WITH_SECURE_CONNECT.0 {
            Err(RevisionError::SecureConnectPort {
                claimed: self,
                highest: Self::HIGHEST_WITH_SECURE_CONNECT,
            })
        } else {
            Ok(())
        }
    }

    /// Refuse `object_type` when this claim is older than the type.
    pub const fn check_object_type(self, object_type: ObjectType) -> Result<(), RevisionError> {
        if self.defines_object_type(object_type) {
            Ok(())
        } else {
            Err(RevisionError::ObjectType {
                object_type,
                claimed: self,
                needs: Self::introducing(object_type),
            })
        }
    }

    /// Protocol_Services_Supported for a device that executes `services`,
    /// at this revision's length. A service this revision's production has
    /// no bit for is left out.
    ///
    /// ```
    /// use bacnet_types::enums::ServiceSupported;
    /// use bacnet_types::protocol_revision::ProtocolRevision;
    ///
    /// let bits = ProtocolRevision::R22
    ///     .services_supported([ServiceSupported::READ_PROPERTY, ServiceSupported::WHO_IS]);
    /// assert_eq!(bits.octets(), [0x00, 0x08, 0x00, 0x00, 0x20, 0x00, 0x00]);
    /// assert_eq!(bits.unused_bits(), 7);
    /// ```
    pub fn services_supported(
        self,
        services: impl IntoIterator<Item = ServiceSupported>,
    ) -> SupportedBits {
        let mut bits = SupportedBits::new(self.services_supported_bits());
        for service in services {
            bits.set(usize::from(service.to_raw()));
        }
        bits
    }

    /// [`services_supported`](Self::services_supported) evaluated at
    /// compile time, for a device whose services are fixed: a firmware
    /// image then carries the finished string and none of the code that
    /// builds it.
    ///
    /// ```
    /// use bacnet_types::enums::ServiceSupported;
    /// use bacnet_types::protocol_revision::{ProtocolRevision, SupportedBits};
    ///
    /// const SERVICES: SupportedBits = ProtocolRevision::DEFAULT
    ///     .services_supported_of(&[ServiceSupported::READ_PROPERTY, ServiceSupported::WHO_IS]);
    /// assert_eq!(
    ///     SERVICES,
    ///     ProtocolRevision::DEFAULT
    ///         .services_supported([ServiceSupported::READ_PROPERTY, ServiceSupported::WHO_IS])
    /// );
    /// ```
    pub const fn services_supported_of(self, services: &[ServiceSupported]) -> SupportedBits {
        let mut bits = SupportedBits::new(self.services_supported_bits());
        let mut next = 0;
        while next < services.len() {
            bits.set(services[next].to_raw() as usize);
            next += 1;
        }
        bits
    }

    /// [`object_types_supported`](Self::object_types_supported) evaluated
    /// at compile time, as
    /// [`services_supported_of`](Self::services_supported_of) is.
    pub const fn object_types_supported_of(self, object_types: &[ObjectType]) -> SupportedBits {
        let mut bits = SupportedBits::new(self.object_types_supported_bits());
        let mut next = 0;
        while next < object_types.len() {
            // Not Network Security: its position stays, never set.
            if object_types[next].to_raw() != ObjectType::NETWORK_SECURITY.to_raw() {
                bits.set(object_types[next].to_raw() as usize);
            }
            next += 1;
        }
        bits
    }

    /// Protocol_Object_Types_Supported for a device that can hold
    /// `object_types`, at this revision's length. A type this revision does
    /// not define, and a proprietary one, has no bit and is left out.
    ///
    /// ```
    /// use bacnet_types::enums::ObjectType;
    /// use bacnet_types::protocol_revision::ProtocolRevision;
    ///
    /// let types = [ObjectType::ANALOG_INPUT, ObjectType::DEVICE, ObjectType::COLOR];
    /// let at_22 = ProtocolRevision::R22.object_types_supported(types);
    /// assert_eq!(at_22.len(), 63);
    /// assert!(!at_22.get(63));
    /// let at_24 = ProtocolRevision::R24.object_types_supported(types);
    /// assert_eq!(at_24.len(), 65);
    /// assert!(at_24.get(63));
    /// ```
    pub fn object_types_supported(
        self,
        object_types: impl IntoIterator<Item = ObjectType>,
    ) -> SupportedBits {
        let mut bits = SupportedBits::new(self.object_types_supported_bits());
        for object_type in object_types {
            // Not Network Security: its position stays, never set.
            if object_type != ObjectType::NETWORK_SECURITY
                && let Ok(bit) = usize::try_from(object_type.to_raw())
            {
                bits.set(bit);
            }
        }
        bits
    }
}

impl Default for ProtocolRevision {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl fmt::Display for ProtocolRevision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl TryFrom<u16> for ProtocolRevision {
    type Error = RevisionError;

    fn try_from(revision: u16) -> Result<Self, RevisionError> {
        Self::new(revision)
    }
}

impl From<ProtocolRevision> for u16 {
    fn from(revision: ProtocolRevision) -> Self {
        revision.get()
    }
}

/// A bit string of one of the two "supported" productions, as long as the
/// claimed revision defines it: what
/// [`ProtocolRevision::services_supported`] and
/// [`ProtocolRevision::object_types_supported`] build. Bit 0 is the high
/// bit of the first octet (Clause 20.2.10).
///
/// It holds up to 128 bits in place, which covers every standard object
/// type number, and owns no heap memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SupportedBits {
    octets: [u8; Self::CAPACITY / 8],
    len: u8,
}

impl SupportedBits {
    /// The most bits one can hold.
    pub const CAPACITY: usize = 128;

    /// `len` clear bits; at most [`Self::CAPACITY`].
    const fn new(len: usize) -> Self {
        assert!(len <= Self::CAPACITY);
        Self {
            octets: [0; Self::CAPACITY / 8],
            len: len as u8,
        }
    }

    /// Set `bit`, when the string is long enough to have it.
    const fn set(&mut self, bit: usize) {
        if bit < self.len() {
            self.octets[bit / 8] |= 0x80 >> (bit % 8);
        }
    }

    /// The number of bits.
    pub const fn len(&self) -> usize {
        self.len as usize
    }

    /// Whether the string has no bits. No revision defines an empty one.
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Whether `bit` is set. A bit past the end is not.
    pub const fn get(&self, bit: usize) -> bool {
        bit < self.len() && self.octets[bit / 8] & (0x80 >> (bit % 8)) != 0
    }

    /// The octets that carry the bits, the last one padded with clear bits.
    pub const fn octets(&self) -> &[u8] {
        self.octets.split_at(self.len().div_ceil(8)).0
    }

    /// How many bits of the last octet are padding: the bit string's
    /// unused-bits count on the wire.
    pub const fn unused_bits(&self) -> u8 {
        (8 - self.len % 8) % 8
    }
}

/// A claimed revision that was refused, or something refused because of
/// the claim (#2846): [`Error::Revision`](crate::error::Error::Revision).
/// Each names the revision involved, so a caller can act on it without
/// reading text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RevisionError {
    /// `requested` is not a step of [`ProtocolRevision::LADDER`].
    OutsideLadder {
        /// The revision asked for.
        requested: u16,
    },
    /// A device claiming `claimed` can't hold an object of `object_type`,
    /// which a later revision introduced. Claim `needs` to hold one; `None`
    /// when no step of the ladder defines the type: it is newer than the
    /// ladder, or the standard removed it.
    ObjectType {
        /// The refused object type.
        object_type: ObjectType,
        /// The device's claim.
        claimed: ProtocolRevision,
        /// The lowest revision to claim for it.
        needs: Option<ProtocolRevision>,
    },
    /// A device claiming `claimed` can't hold an object with `property`,
    /// which a later revision introduced: the object was set up with
    /// something newer than the claim. Claim `needs` to hold it; `None`
    /// when the property is newer than the ladder.
    Property {
        /// The refused object's type.
        object_type: ObjectType,
        /// The property newer than the claim.
        property: PropertyIdentifier,
        /// The device's claim.
        claimed: ProtocolRevision,
        /// The lowest revision to claim for it.
        needs: Option<ProtocolRevision>,
    },
    /// The Channel `object` holds a value of a choice revision `needs`
    /// introduced (an xy colour or a colour command), so its device can't
    /// claim `claimed`: write the Channel another value first.
    ChannelValue {
        /// The Channel holding the value.
        object: ObjectIdentifier,
        /// The claim it does not fit.
        claimed: ProtocolRevision,
        /// The lowest revision to claim for it.
        needs: ProtocolRevision,
    },
    /// A Device object states one revision and the database it joins, or
    /// the identity it is checked against, claims another.
    Mismatch {
        /// What the Device's Protocol_Revision reads.
        device: u64,
        /// The claim it has to match.
        claimed: ProtocolRevision,
    },
    /// An object database claims one revision and the device identity it is
    /// to be served under claims another. Make the database with the
    /// identity's claim, or set it before the start.
    Database {
        /// What the database claims.
        database: ProtocolRevision,
        /// What the identity claims.
        claimed: ProtocolRevision,
    },
    /// The claim of a database can't change while a server or an endpoint
    /// serves it: the claim is fixed from their start to their stop.
    Serving {
        /// The claim the database keeps.
        claimed: ProtocolRevision,
    },
    /// A device with a BACnet/SC port can't claim `claimed` yet: from
    /// revision 24 such a port must take writes to its certificate files,
    /// and to its direct-connect settings where it has them, each waiting
    /// for activation (Addendum 135-2020cc), which this stack's Network Port
    /// object does not take yet (#2852). The highest claim it can make is
    /// `highest`. A server or endpoint refuses it at start on a BACnet/SC
    /// link, and the port object itself in any database that holds it.
    SecureConnectPort {
        /// The refused claim.
        claimed: ProtocolRevision,
        /// The highest claim a device with a BACnet/SC port can make.
        highest: ProtocolRevision,
    },
}

impl fmt::Display for RevisionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::OutsideLadder { requested } => {
                write!(
                    f,
                    "protocol revision {requested} is not one this stack can claim (supported:"
                )?;
                for step in ProtocolRevision::LADDER {
                    write!(f, " {step}")?;
                }
                f.write_str(")")
            }
            Self::ObjectType {
                object_type,
                claimed,
                needs: Some(needs),
            } => write!(
                f,
                "object type {object_type} needs a claimed protocol revision of {needs}; the \
                 device claims {claimed}"
            ),
            Self::ObjectType {
                object_type,
                claimed,
                needs: None,
            } => write!(
                f,
                "no protocol revision this stack can claim defines object type {object_type}; \
                 the device claims {claimed}"
            ),
            Self::Property {
                object_type,
                property,
                claimed,
                needs: Some(needs),
            } => write!(
                f,
                "property {property} of object type {object_type} needs a claimed protocol \
                 revision of {needs}; the device claims {claimed}"
            ),
            Self::Property {
                object_type,
                property,
                claimed,
                needs: None,
            } => write!(
                f,
                "no protocol revision this stack can claim defines property {property} of \
                 object type {object_type}; the device claims {claimed}"
            ),
            Self::ChannelValue {
                object,
                claimed,
                needs,
            } => write!(
                f,
                "Channel {} holds a colour value, which needs a claimed protocol revision of \
                 {needs}; it can't be in a device claiming {claimed}",
                object.instance_number()
            ),
            Self::Mismatch { device, claimed } => write!(
                f,
                "the Device object states protocol revision {device} where {claimed} is claimed"
            ),
            Self::Database { database, claimed } => write!(
                f,
                "the object database claims protocol revision {database} where the device \
                 identity claims {claimed}"
            ),
            Self::Serving { claimed } => write!(
                f,
                "the claimed protocol revision stays {claimed} while a server or endpoint \
                 serves the database"
            ),
            Self::SecureConnectPort { claimed, highest } => write!(
                f,
                "a device with a BACnet/SC port can't claim protocol revision {claimed} yet: \
                 that revision has the port take writes to its certificate files and \
                 settings, which its Network Port object does not take (#2852); claim \
                 {highest} or lower"
            ),
        }
    }
}

impl core::error::Error for RevisionError {}

#[cfg(test)]
#[path = "protocol_revision_tests.rs"]
mod marks_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ladder_is_ascending_and_starts_at_the_default() {
        assert_eq!(ProtocolRevision::LADDER[0], ProtocolRevision::DEFAULT);
        assert!(ProtocolRevision::LADDER.is_sorted_by(|a, b| a < b));
        for &step in ProtocolRevision::LADDER {
            assert_eq!(ProtocolRevision::new(step.get()), Ok(step));
            assert_eq!(ProtocolRevision::try_from(step.get()), Ok(step));
            assert_eq!(u16::from(step), step.get());
        }
    }

    #[test]
    fn a_revision_outside_the_ladder_is_refused() {
        for requested in [0, 1, 14, 21, 25, 30, u16::MAX] {
            assert_eq!(
                ProtocolRevision::new(requested),
                Err(RevisionError::OutsideLadder { requested }),
            );
        }
    }

    #[test]
    fn bit_string_lengths_never_shrink_up_the_ladder() {
        for pair in ProtocolRevision::LADDER.windows(2) {
            assert!(pair[0].services_supported_bits() <= pair[1].services_supported_bits());
            assert!(pair[0].object_types_supported_bits() <= pair[1].object_types_supported_bits());
        }
        for &step in ProtocolRevision::LADDER {
            assert!(step.services_supported_bits() <= SupportedBits::CAPACITY);
            assert!(step.object_types_supported_bits() <= SupportedBits::CAPACITY);
        }
    }

    #[test]
    fn object_types_follow_the_claim() {
        let r22 = ProtocolRevision::R22;
        assert_eq!(r22.object_types_supported_bits(), 63);
        assert_eq!(ProtocolRevision::R23.object_types_supported_bits(), 63);
        assert_eq!(ProtocolRevision::R24.object_types_supported_bits(), 65);
        assert!(r22.defines_object_type(ObjectType::AUDIT_REPORTER));
        assert_eq!(
            r22.check_object_type(ObjectType::COLOR),
            Err(RevisionError::ObjectType {
                object_type: ObjectType::COLOR,
                claimed: r22,
                needs: Some(ProtocolRevision::R24),
            })
        );
        assert!(
            ProtocolRevision::R23
                .check_object_type(ObjectType::COLOR_TEMPERATURE)
                .is_err()
        );
        assert_eq!(
            ProtocolRevision::R24.check_object_type(ObjectType::COLOR),
            Ok(())
        );
        // A vendor's type is no revision's.
        assert_eq!(r22.check_object_type(ObjectType::from_raw(128)), Ok(()));
        assert_eq!(r22.check_object_type(ObjectType::from_raw(1023)), Ok(()));
        // A standard number no step defines.
        let unknown = ObjectType::from_raw(65);
        for &step in ProtocolRevision::LADDER {
            assert_eq!(
                step.check_object_type(unknown),
                Err(RevisionError::ObjectType {
                    object_type: unknown,
                    claimed: step,
                    needs: None,
                })
            );
        }
    }

    #[test]
    fn a_type_past_the_claim_gets_no_bit() {
        let types = [
            ObjectType::ANALOG_INPUT,
            ObjectType::COLOR,
            ObjectType::from_raw(128),
        ];
        let bits = ProtocolRevision::R22.object_types_supported(types);
        assert_eq!(bits.len(), 63);
        assert_eq!(bits.octets().len(), 8);
        assert_eq!(bits.unused_bits(), 1);
        assert_eq!(bits.octets(), [0x80, 0, 0, 0, 0, 0, 0, 0]);
        let bits = ProtocolRevision::R24.object_types_supported(types);
        assert_eq!(bits.len(), 65);
        assert_eq!(bits.octets().len(), 9);
        assert_eq!(bits.unused_bits(), 7);
        assert_eq!(bits.octets(), [0x80, 0, 0, 0, 0, 0, 0, 0x01, 0]);
    }

    #[test]
    fn services_are_packed_from_the_high_bit() {
        for &step in ProtocolRevision::LADDER {
            let bits = step.services_supported([
                ServiceSupported::ACKNOWLEDGE_ALARM,
                ServiceSupported::from_raw(48),
                // No production on the ladder has this bit.
                ServiceSupported::from_raw(49),
            ]);
            assert_eq!(bits.len(), 49);
            assert_eq!(bits.unused_bits(), 7);
            assert_eq!(bits.octets(), [0x80, 0, 0, 0, 0, 0, 0x80]);
            assert!(bits.get(0) && bits.get(48) && !bits.get(49) && !bits.get(1));
            assert!(!bits.is_empty());
        }
    }

    #[test]
    fn the_compile_time_builders_match_the_iterator_ones() {
        let services = [
            ServiceSupported::READ_PROPERTY,
            ServiceSupported::WHO_IS,
            ServiceSupported::from_raw(48),
            ServiceSupported::from_raw(49),
        ];
        let types = [
            ObjectType::ANALOG_INPUT,
            ObjectType::AUDIT_REPORTER,
            ObjectType::COLOR,
            ObjectType::COLOR_TEMPERATURE,
            ObjectType::from_raw(65),
            ObjectType::from_raw(300),
        ];
        for &claimed in ProtocolRevision::LADDER {
            assert_eq!(
                claimed.services_supported_of(&services),
                claimed.services_supported(services)
            );
            assert_eq!(
                claimed.object_types_supported_of(&types),
                claimed.object_types_supported(types)
            );
        }
    }

    #[test]
    fn the_secure_connect_limit_names_both_revisions() {
        use crate::data_link::DataLink;
        assert_eq!(
            ProtocolRevision::HIGHEST,
            *ProtocolRevision::LADDER.last().unwrap()
        );
        for link in [
            DataLink::Bip,
            DataLink::Bip6,
            DataLink::Mstp,
            DataLink::Ethernet,
        ] {
            for step in ProtocolRevision::LADDER {
                assert_eq!(step.check_data_link(link), Ok(()), "{link:?} {step}");
            }
        }
        assert_eq!(ProtocolRevision::R22.check_data_link(DataLink::Sc), Ok(()));
        assert_eq!(ProtocolRevision::R23.check_data_link(DataLink::Sc), Ok(()));
        let refused = ProtocolRevision::R24
            .check_data_link(DataLink::Sc)
            .unwrap_err();
        assert_eq!(
            refused,
            RevisionError::SecureConnectPort {
                claimed: ProtocolRevision::R24,
                highest: ProtocolRevision::R23,
            }
        );
        let text = std::format!("{refused}");
        assert!(
            text.contains("24") && text.contains("23") && text.contains("#2852"),
            "{text}"
        );
    }

    /// Clause 21 keeps position 38 as a removed entry: no step defines
    /// Network Security, and the refusal doesn't call it a newer type.
    #[test]
    fn the_removed_object_type_belongs_to_no_step() {
        let removed = ObjectType::NETWORK_SECURITY;
        assert_eq!(removed.to_raw(), 38);
        assert_eq!(ProtocolRevision::introducing(removed), None);
        for step in ProtocolRevision::LADDER {
            assert!(!step.defines_object_type(removed));
            let bits = step.object_types_supported([removed, ObjectType::DEVICE]);
            assert!(!bits.get(38));
            assert!(bits.get(8));
            let text = std::format!("{}", step.check_object_type(removed).unwrap_err());
            assert!(text.starts_with("no protocol revision"), "{text}");
        }
        // Its neighbours are ordinary revision-22 types.
        assert_eq!(
            ProtocolRevision::introducing(ObjectType::from_raw(37)),
            Some(ProtocolRevision::R22)
        );
        assert_eq!(
            ProtocolRevision::introducing(ObjectType::from_raw(39)),
            Some(ProtocolRevision::R22)
        );
    }

    /// Every identifier the stack names past the 135-2020 set (which ends
    /// at Device_UUID, 507), with the addendum that numbers it and the
    /// revision that addendum belongs to. The count holds the list to the
    /// enum: a constant added past 507 has to be given its revision here.
    #[test]
    fn each_property_past_the_2020_set_has_its_addendums_revision() {
        use PropertyIdentifier as P;
        const R24: Option<ProtocolRevision> = Some(ProtocolRevision::R24);
        let table = [
            // Addendum 135-2020cc.
            (P::ADDITIONAL_REFERENCE_PORTS, 508, R24),
            (P::CERTIFICATE_SIGNING_REQUEST_FILE, 509, R24),
            (P::COMMAND_VALIDATION_RESULT, 510, R24),
            (P::ISSUER_CERTIFICATE_FILES, 511, R24),
            (P::MAX_BVLC_LENGTH_ACCEPTED, 4_194_304, R24),
            (P::MAX_NPDU_LENGTH_ACCEPTED, 4_194_305, R24),
            (P::OPERATIONAL_CERTIFICATE_FILE, 4_194_306, R24),
            (P::CURRENT_HEALTH, 4_194_307, R24),
            (P::SC_CONNECT_WAIT_TIMEOUT, 4_194_308, R24),
            (P::SC_DIRECT_CONNECT_ACCEPT_ENABLE, 4_194_309, R24),
            (P::SC_DIRECT_CONNECT_ACCEPT_URIS, 4_194_310, R24),
            (P::SC_DIRECT_CONNECT_BINDING, 4_194_311, R24),
            (P::SC_DIRECT_CONNECT_CONNECTION_STATUS, 4_194_312, R24),
            (P::SC_DIRECT_CONNECT_INITIATE_ENABLE, 4_194_313, R24),
            (P::SC_DISCONNECT_WAIT_TIMEOUT, 4_194_314, R24),
            (P::SC_FAILED_CONNECTION_REQUESTS, 4_194_315, R24),
            (P::SC_FAILOVER_HUB_CONNECTION_STATUS, 4_194_316, R24),
            (P::SC_FAILOVER_HUB_URI, 4_194_317, R24),
            (P::SC_HUB_CONNECTOR_STATE, 4_194_318, R24),
            (P::SC_HUB_FUNCTION_ACCEPT_URIS, 4_194_319, R24),
            (P::SC_HUB_FUNCTION_BINDING, 4_194_320, R24),
            (P::SC_HUB_FUNCTION_CONNECTION_STATUS, 4_194_321, R24),
            (P::SC_HUB_FUNCTION_ENABLE, 4_194_322, R24),
            (P::SC_HEARTBEAT_TIMEOUT, 4_194_323, R24),
            (P::SC_PRIMARY_HUB_CONNECTION_STATUS, 4_194_324, R24),
            (P::SC_PRIMARY_HUB_URI, 4_194_325, R24),
            (P::SC_MAXIMUM_RECONNECT_TIME, 4_194_326, R24),
            (P::SC_MINIMUM_RECONNECT_TIME, 4_194_327, R24),
            // Addendum 135-2020ca, numbered by its errata of 2023-01-05.
            (P::COLOR_OVERRIDE, 4_194_328, R24),
            (P::COLOR_REFERENCE, 4_194_329, R24),
            (P::DEFAULT_COLOR, 4_194_330, R24),
            (P::DEFAULT_COLOR_TEMPERATURE, 4_194_331, R24),
            (P::OVERRIDE_COLOR_REFERENCE, 4_194_332, R24),
            // Addendum 135-2020bv.
            (P::WRITE_EVERY_SCHEDULED_ACTION, 4_194_333, R24),
            // Addendum 135-2020ca again.
            (P::COLOR_COMMAND, 4_194_334, R24),
            (P::HIGH_END_TRIM, 4_194_335, R24),
            (P::LOW_END_TRIM, 4_194_336, R24),
            (P::TRIM_FADE_TIME, 4_194_337, R24),
            // Addenda 135-2020bx (27), cj (28) and cp (29): past the ladder.
            (P::DEVICE_ADDRESS_PROXY_ENABLE, 4_194_338, None),
            (P::DEVICE_ADDRESS_PROXY_TABLE, 4_194_339, None),
            (P::DEVICE_ADDRESS_PROXY_TIMEOUT, 4_194_340, None),
            (P::DEFAULT_ON_VALUE, 4_194_341, None),
            (P::LAST_ON_VALUE, 4_194_342, None),
            (P::AUTHORIZATION_CACHE, 4_194_343, None),
            (P::AUTHORIZATION_GROUPS, 4_194_344, None),
            (P::AUTHORIZATION_POLICY, 4_194_345, None),
            (P::AUTHORIZATION_SCOPE, 4_194_346, None),
            (P::AUTHORIZATION_SERVER, 4_194_347, None),
            (P::AUTHORIZATION_STATUS, 4_194_348, None),
            (P::MAX_PROXIED_I_AMS_PER_SECOND, 4_194_349, None),
        ];
        for (property, raw, revision) in table {
            assert_eq!(property.to_raw(), raw, "{property}");
            assert_eq!(
                ProtocolRevision::introducing_property(property),
                revision,
                "{property}"
            );
        }
        let last_of_2020 = P::DEVICE_UUID.to_raw();
        let named_past_2020 = P::ALL_NAMED
            .iter()
            .filter(|(_, property)| property.to_raw() > last_of_2020)
            .count();
        assert_eq!(named_past_2020, table.len());
        for &(_, property) in P::ALL_NAMED {
            if property.to_raw() <= last_of_2020 {
                assert_eq!(
                    ProtocolRevision::introducing_property(property),
                    Some(ProtocolRevision::R22),
                    "{property}"
                );
            }
        }
    }

    /// The vendor range is no revision's. Past the last identifier of the
    /// ladder's top step come those of revisions 27 to 29 (Addenda bx, cj
    /// and cp: 4194338 to 4194349) and whatever follows: no claim on the
    /// ladder serves them.
    #[test]
    fn a_property_later_than_the_ladder_is_refused_at_every_claim() {
        use PropertyIdentifier as P;
        for vendor in [512, 4_194_303] {
            assert_eq!(
                ProtocolRevision::introducing_property(P::from_raw(vendor)),
                Some(ProtocolRevision::R22),
            );
        }
        for later in [
            4_194_338,
            4_194_340,
            4_194_342,
            4_194_349,
            4_194_350,
            u32::MAX,
        ] {
            let property = P::from_raw(later);
            assert_eq!(ProtocolRevision::introducing_property(property), None);
            for &step in ProtocolRevision::LADDER {
                assert!(!step.defines_property(property), "{later} at {step}");
            }
        }
        assert!(!ProtocolRevision::R23.defines_property(P::HIGH_END_TRIM));
        assert!(ProtocolRevision::R24.defines_property(P::HIGH_END_TRIM));
        assert!(ProtocolRevision::R22.defines_property(P::from_raw(600)));
    }

    #[test]
    fn each_refusal_names_the_revision_to_claim() {
        let color = ProtocolRevision::R22
            .check_object_type(ObjectType::COLOR)
            .unwrap_err();
        assert!(std::format!("{color}").contains("needs a claimed protocol revision of 24"));
        let outside = ProtocolRevision::new(21).unwrap_err();
        assert!(std::format!("{outside}").contains("supported: 22 23 24"));
        let property = RevisionError::Property {
            object_type: ObjectType::LIGHTING_OUTPUT,
            property: PropertyIdentifier::from_raw(4194327),
            claimed: ProtocolRevision::R22,
            needs: Some(ProtocolRevision::R24),
        };
        assert!(std::format!("{property}").contains("revision of 24"));
        let later = RevisionError::Property {
            object_type: ObjectType::LIGHTING_OUTPUT,
            property: PropertyIdentifier::from_raw(4_194_341),
            claimed: ProtocolRevision::R24,
            needs: None,
        };
        assert!(std::format!("{later}").contains("no protocol revision this stack can claim"));
    }
}
