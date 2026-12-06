//! Service handlers for incoming BACnet requests.
//!
//! Each handler function processes a decoded service request against an
//! ObjectDatabase and returns the encoded response bytes.

use std::collections::HashSet;

use bacnet_encoding::npdu::NpduAddress;
use bacnet_encoding::primitives::encode_property_value;
use bacnet_objects::database::ObjectDatabase;
#[cfg(test)]
use bacnet_services::alarm_event::{GetEventInformationAck, GetEventInformationRequest};
use bacnet_services::device_mgmt::{DeviceCommunicationControlRequest, ReinitializeDeviceRequest};
use bacnet_services::object_mgmt::{CreateObjectRequest, DeleteObjectRequest, ObjectSpecifier};
#[cfg(test)]
use bacnet_services::read_property::ReadPropertyRequest;
#[cfg(test)]
use bacnet_services::rpm::{
    ReadPropertyMultipleACK, ReadPropertyMultipleRequest, ReadResultElement,
};
#[cfg(test)]
use bacnet_services::write_property::WritePropertyRequest;
#[cfg(test)]
use bacnet_types::MacAddr;
#[cfg(test)]
use bacnet_types::constructed::BACnetObjectPropertyReference;
#[cfg(test)]
use bacnet_types::enums::EventType;
use bacnet_types::enums::{
    EnableDisable, ErrorClass, ErrorCode, EventState, ObjectType, PropertyIdentifier, RejectReason,
};
use bacnet_types::error::{Error, ErrorDetail};
#[cfg(test)]
use bacnet_types::primitives::BACnetTimeStamp;
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};

use bytes::BytesMut;

use crate::cov::CovSubscriptionTable;
use crate::device_view::DeviceReadContext;
#[cfg(test)]
use bacnet_device_core::cov::{CovNotificationKind, CovSubscription};
use bacnet_device_core::cov::{CovSubscriptionSnapshot, SubscriberEndpoint};

mod alarm_event;
mod audit_log_query;
mod audit_notification;
#[cfg(any(test, feature = "test-support"))]
mod configured;
mod cov;
pub(crate) mod device_mgmt;
mod file;
mod list;
mod object_mgmt;
#[cfg(test)]
mod read_property;
mod read_range;
#[cfg(test)]
mod rpm_budget;
#[cfg(test)]
mod write_property;

pub use alarm_event::*;
pub(crate) use audit_log_query::*;
pub use audit_notification::*;
#[cfg(any(test, feature = "test-support"))]
pub use configured::*;
pub(crate) use cov::*;
#[cfg(test)]
pub(crate) use device_mgmt::*;
pub(crate) use file::*;
pub(crate) use list::*;
pub(crate) use object_mgmt::*;
#[cfg(test)]
pub(crate) use read_property::*;
pub(crate) use read_range::*;
#[cfg(test)]
pub(crate) use rpm_budget::{handle_rpm_budgeted, handle_rpm_budgeted_observed};
#[cfg(test)]
pub(crate) use write_property::*;

#[cfg(test)]
mod tests;
