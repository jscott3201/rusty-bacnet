//! A Channel's Present_Value write as the server passes it on to the
//! Channel's members (Clause 12.53). Reached through [`host`](crate::host).

use alloc::vec::Vec;

use bacnet_types::constructed::BACnetDeviceObjectPropertyReference;
use bacnet_types::primitives::PropertyValue;

use super::MemberDatatype;

/// One member a distribution writes.
#[derive(Debug, Clone, PartialEq)]
pub struct ChannelMember {
    /// The property written; never an empty reference. One naming a Device
    /// other than this one is written in that device.
    pub reference: BACnetDeviceObjectPropertyReference,
    /// Milliseconds after the distribution starts before this member is
    /// written: its Execution_Delay element.
    pub delay_ms: u32,
    /// The member's zero-based slot in List_Of_Object_Property_References.
    pub slot: usize,
    /// For a member in another device, the datatype an earlier distribution
    /// learned for it, if any (#1342).
    pub learned: Option<MemberDatatype>,
}

/// A Channel's Present_Value write, for the server to pass on.
#[derive(Debug, Clone, PartialEq)]
pub struct ChannelDistribution {
    /// The value written, before any coercion.
    pub value: PropertyValue,
    /// The priority the write carried, which each member write carries too.
    pub priority: Option<u8>,
    /// The members to write, in list order.
    pub members: Vec<ChannelMember>,
}
