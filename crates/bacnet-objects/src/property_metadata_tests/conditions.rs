//! Which presence conditions require their rows and which only admit them,
//! and the objects whose conditional rows count as required while served
//! (#2959).
use super::*;
use crate::audit::{AuditReporterObject, AuditSendDelay};
use crate::event_enrollment::EventEnrollmentObject;
use crate::notification_forwarder::NotificationForwarderObject;
use PropertyPresenceCondition as C;
use bacnet_types::constructed::BACnetPortPermission;
use bacnet_types::enums::EventType;

/// The expected answer for each condition. The match is exhaustive, so a
/// new condition fails to compile here until it is classified.
fn requires(condition: PropertyPresenceCondition) -> bool {
    match condition {
        C::IntrinsicReportingOptional
        | C::ObjectAuditReporting
        | C::CommandableAuditReporting
        | C::PairedText
        | C::LiftGroup => false,
        C::Commandable
        | C::IntrinsicReportingRequired
        | C::AuditReporting
        | C::ValueSourceTracking
        | C::CommandableValueSourceTracking
        | C::LightingTrims
        | C::LightingColor
        | C::MonitoredBacnetProperty
        | C::ClockAlignedLogging
        | C::ApplicationProtocolLevel
        | C::NotPointToPoint
        | C::BacnetIpPort
        | C::BacnetIpMulticast
        | C::NatTraversalCapable
        | C::NatTraversalConfigured
        | C::BbmdCapable
        | C::ForeignDeviceMode
        | C::BacnetIpv6Application
        | C::Ipv6Port
        | C::CovReporting
        | C::PresentValueWritableInService
        | C::Segmentation
        | C::FaultAlgorithm
        | C::DeviceClock
        | C::UtcTimeSynchronization
        | C::BackupAndRestore
        | C::CovSubscriptionService
        | C::AuditSendDelay
        | C::BacnetScDevice
        | C::ScDirectInitiate
        | C::ScDirectAccept
        | C::ScDirectConnect
        | C::ScHubFunction
        | C::ScFailedRequests => true,
    }
}

#[test]
fn an_optional_row_is_required_exactly_under_a_requiring_condition() {
    let all = [
        C::Commandable,
        C::IntrinsicReportingRequired,
        C::IntrinsicReportingOptional,
        C::AuditReporting,
        C::ObjectAuditReporting,
        C::CommandableAuditReporting,
        C::ValueSourceTracking,
        C::CommandableValueSourceTracking,
        C::PairedText,
        C::LightingTrims,
        C::LightingColor,
        C::MonitoredBacnetProperty,
        C::ClockAlignedLogging,
        C::ApplicationProtocolLevel,
        C::NotPointToPoint,
        C::BacnetIpPort,
        C::BacnetIpMulticast,
        C::NatTraversalCapable,
        C::NatTraversalConfigured,
        C::BbmdCapable,
        C::ForeignDeviceMode,
        C::BacnetIpv6Application,
        C::Ipv6Port,
        C::CovReporting,
        C::PresentValueWritableInService,
        C::Segmentation,
        C::FaultAlgorithm,
        C::DeviceClock,
        C::UtcTimeSynchronization,
        C::BackupAndRestore,
        C::CovSubscriptionService,
        C::AuditSendDelay,
        C::LiftGroup,
        C::BacnetScDevice,
        C::ScDirectInitiate,
        C::ScDirectAccept,
        C::ScDirectConnect,
        C::ScHubFunction,
        C::ScFailedRequests,
    ];
    let property = PropertyIdentifier::DESCRIPTION;
    for condition in all {
        let row = PropertyMetadata::new(
            property,
            PropertyConformance::Optional,
            Some(condition),
            PropertyWriteCapability::ReadOnly,
        );
        assert_eq!(row.is_required(), requires(condition), "{condition:?}");
    }
    let plain = PropertyMetadata::new(
        property,
        PropertyConformance::Optional,
        None,
        PropertyWriteCapability::ReadOnly,
    );
    assert!(!plain.is_required());
}

fn required(object: &dyn BACnetObject, property: PropertyIdentifier) -> Option<bool> {
    object
        .property_metadata()
        .iter()
        .find(|row| row.property_identifier == property)
        .map(|row| row.is_required())
}

/// Table 12-14 footnote 2: an enrollment applies fault algorithms other than
/// NONE, so it requires both fault rows (#180).
#[test]
fn an_event_enrollment_requires_its_fault_rows() {
    let ee = EventEnrollmentObject::new(1, "EE", EventType::CHANGE_OF_STATE).unwrap();
    for property in [
        PropertyIdentifier::FAULT_TYPE,
        PropertyIdentifier::FAULT_PARAMETERS,
    ] {
        assert_eq!(required(&ee, property), Some(true), "{property:?}");
    }
}

/// Table 12-82 footnote 2: a reporter that delays requires both rows.
#[test]
fn a_delaying_audit_reporter_requires_its_delay_rows() {
    let mut reporter = AuditReporterObject::new(1, "delay").unwrap();
    let rows = [
        PropertyIdentifier::MAXIMUM_SEND_DELAY,
        PropertyIdentifier::SEND_NOW,
    ];
    for property in rows {
        assert_eq!(required(&reporter, property), None, "{property:?}");
    }
    reporter
        .set_maximum_send_delay(Some(AuditSendDelay::new(5).unwrap()))
        .unwrap();
    for property in rows {
        assert_eq!(required(&reporter, property), Some(true), "{property:?}");
    }
}

/// Table 12-58 footnote 1 requires Port_Filter only on a device that
/// routes, which a server's start tells the object (#3379): until then a
/// configured one stays optional (#2959 review).
#[test]
fn a_configured_port_filter_stays_optional_off_a_router() {
    let mut forwarder = NotificationForwarderObject::new(1, "NF").unwrap();
    let property = PropertyIdentifier::PORT_FILTER;
    assert_eq!(required(&forwarder, property), None);
    forwarder.set_port_filter(Some(vec![BACnetPortPermission {
        port_id: 0,
        enabled: true,
    }]));
    assert_eq!(required(&forwarder, property), Some(false));
}
