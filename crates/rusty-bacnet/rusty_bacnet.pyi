"""Type stubs for rusty_bacnet — Python bindings for the BACnet protocol stack (ASHRAE 135-2020).

Generated from the actual PyO3 source code. Enum classes expose all standard constants
as class attributes; vendor-proprietary values are available via ``from_raw()``.
"""

from __future__ import annotations

import datetime
import enum
import ipaddress
import os
import pathlib
from collections.abc import Callable, Iterable, Iterator, Mapping, Sequence
from typing import (
    Any,
    Awaitable,
    Literal,
    NotRequired,
    Optional,
    TypedDict,
    Union,
    final,
    type_check_only,
)

# The compiled module's public names, which the package re-exports: every
# runtime class, exception, constant and function. stubtest compares the two.
__all__ = [
    "AbortReason",
    "AcknowledgmentFilter",
    "AuditOperation",
    "BACnetClient",
    "BACnetNode",
    "BACnetRouter",
    "BACnetServer",
    "BACnetTimeStamp",
    "BacnetAbortError",
    "BacnetAmbiguousDeviceError",
    "BacnetBvlcNakError",
    "BacnetBvlcUnexpectedResponseError",
    "BacnetCertificateUnsendableError",
    "BacnetError",
    "BacnetFileEmptiedError",
    "BacnetFileMayBeEmptyError",
    "BacnetLogNotAdvancingError",
    "BacnetLookupError",
    "BacnetNetworkRejectError",
    "BacnetNoCertificateFilesError",
    "BacnetNoPriorityArrayError",
    "BacnetNotScPortError",
    "BacnetOtherDeviceError",
    "BacnetPagingError",
    "BacnetProtocolError",
    "BacnetReadBackError",
    "BacnetReadRangeViolationError",
    "BacnetRejectError",
    "BacnetRouterCloseError",
    "BacnetScPortError",
    "BacnetScPortRefusedError",
    "BacnetStateError",
    "BacnetTimeoutError",
    "BacnetTransportError",
    "BacnetVerdictUnreadError",
    "BacnetWriteDeniedError",
    "Bbmd",
    "BipEndpoint",
    "BipRouterPort",
    "BitString",
    "CovNotification",
    "CovNotificationIterator",
    "CovNotificationMultiple",
    "Device",
    "DeviceSummary",
    "Discovered",
    "DiscoveredDevice",
    "DiscoveredRouter",
    "EnableDisable",
    "EngineeringUnits",
    "EnrollmentSummaryEventStateFilter",
    "ErrorClass",
    "ErrorCode",
    "EventState",
    "EventType",
    "FieldNode",
    "ForeignDevice",
    "Frame",
    "FrameIterator",
    "FrameSummary",
    "IAmArrival",
    "IAmArrivalIterator",
    "IHave",
    "IHaveIterator",
    "Inventory",
    "Inventory223Experimental",
    "LifeSafetyOperation",
    "MessagePriority",
    "MstpEndpoint",
    "Multicast",
    "MutationContext",
    "NetworkReport",
    "NetworkReportIterator",
    "NotifyType",
    "Object223Experimental",
    "ObjectIdentifier",
    "ObjectList",
    "ObjectType",
    "Point",
    "PointIterator",
    "Polarity",
    "PriorityView",
    "PropertyDecodeResult",
    "PropertyIdentifier",
    "PropertyReadContext",
    "PropertyValue",
    "Reading",
    "Readings",
    "ReinitializeRequest",
    "ReinitializedState",
    "RejectReason",
    "Reliability",
    "RoutedPathLimit",
    "RoutedTarget",
    "RouterCleanupFailure",
    "RouterPortInfo",
    "RouterRoute",
    "RoutingTable",
    "RoutingTableEntry",
    "ScCertificateMetadata",
    "ScEndpoint",
    "ScEvent",
    "ScEventIterator",
    "ScExtensionInspection",
    "ScHub",
    "ScHubCertificateBinding",
    "ScInspectedCertificate",
    "ScInspectionFinding",
    "ScKeyFilePermissions",
    "ScLinkStatus",
    "ScPeerCertificate",
    "ScPeerInfo",
    "ScPemInspection",
    "ScPortChangeContext",
    "ScPortFiles",
    "ScPortValidation",
    "ScPortVerdict",
    "ScReconnect",
    "ScStagedCertificate",
    "ScSubjectAltName",
    "ScUntrustedPeerInfo",
    "Segmentation",
    "ShedRequest",
    "TagNode",
    "UNSPECIFIED",
    "VTClass",
    "Value",
    "Watch",
    "WatchMove",
    "WatchReason",
    "WatchRestart",
    "WatchUpdate",
    "WritePolicy",
    "WritePreview",
    "Written",
    "decode_frame",
    "decode_frame_tree",
    "decode_log_records",
    "decode_property_as",
    "enum_name",
    "inspect_sc_pem",
    "inspect_sc_pem_files",
    "list_serial_ports",
    "refresh_logging",
]

UNSPECIFIED: Literal[255]
"""What an unspecified date or time field holds, the year included: dates
are ``(year, month, day, day_of_week)`` with the full year, and times
``(hour, minute, second, hundredths)``. ``datetime.date(255, ...)`` is the
year 255 AD, not a wildcard."""


# ---------------------------------------------------------------------------
# Enum types
# ---------------------------------------------------------------------------

@final
class ObjectType:
    """BACnet object type enumeration (Clause 12).

    Standard types 0-64; vendor-proprietary 128-1023.
    Use ``ObjectType.from_raw(n)`` for values not listed here.
    """

    # Standard types (0-64)
    ANALOG_INPUT: ObjectType
    ANALOG_OUTPUT: ObjectType
    ANALOG_VALUE: ObjectType
    BINARY_INPUT: ObjectType
    BINARY_OUTPUT: ObjectType
    BINARY_VALUE: ObjectType
    CALENDAR: ObjectType
    COMMAND: ObjectType
    DEVICE: ObjectType
    EVENT_ENROLLMENT: ObjectType
    FILE: ObjectType
    GROUP: ObjectType
    LOOP: ObjectType
    MULTI_STATE_INPUT: ObjectType
    MULTI_STATE_OUTPUT: ObjectType
    NOTIFICATION_CLASS: ObjectType
    PROGRAM: ObjectType
    SCHEDULE: ObjectType
    AVERAGING: ObjectType
    MULTI_STATE_VALUE: ObjectType
    TREND_LOG: ObjectType
    LIFE_SAFETY_POINT: ObjectType
    LIFE_SAFETY_ZONE: ObjectType
    ACCUMULATOR: ObjectType
    PULSE_CONVERTER: ObjectType
    EVENT_LOG: ObjectType
    GLOBAL_GROUP: ObjectType
    TREND_LOG_MULTIPLE: ObjectType
    LOAD_CONTROL: ObjectType
    STRUCTURED_VIEW: ObjectType
    ACCESS_DOOR: ObjectType
    TIMER: ObjectType
    ACCESS_CREDENTIAL: ObjectType
    ACCESS_POINT: ObjectType
    ACCESS_RIGHTS: ObjectType
    ACCESS_USER: ObjectType
    ACCESS_ZONE: ObjectType
    CREDENTIAL_DATA_INPUT: ObjectType
    NETWORK_SECURITY: ObjectType
    BITSTRING_VALUE: ObjectType
    CHARACTERSTRING_VALUE: ObjectType
    DATEPATTERN_VALUE: ObjectType
    DATE_VALUE: ObjectType
    DATETIMEPATTERN_VALUE: ObjectType
    DATETIME_VALUE: ObjectType
    INTEGER_VALUE: ObjectType
    LARGE_ANALOG_VALUE: ObjectType
    OCTETSTRING_VALUE: ObjectType
    POSITIVE_INTEGER_VALUE: ObjectType
    TIMEPATTERN_VALUE: ObjectType
    TIME_VALUE: ObjectType
    NOTIFICATION_FORWARDER: ObjectType
    ALERT_ENROLLMENT: ObjectType
    CHANNEL: ObjectType
    LIGHTING_OUTPUT: ObjectType
    BINARY_LIGHTING_OUTPUT: ObjectType
    NETWORK_PORT: ObjectType
    ELEVATOR_GROUP: ObjectType
    ESCALATOR: ObjectType
    LIFT: ObjectType
    STAGING: ObjectType
    AUDIT_REPORTER: ObjectType
    AUDIT_LOG: ObjectType
    COLOR: ObjectType
    COLOR_TEMPERATURE: ObjectType

    @staticmethod
    def from_raw(value: int) -> ObjectType: ...
    def to_raw(self) -> int: ...
    @property
    def name(self) -> str | None:
        """The constant's name (``"ANALOG_INPUT"``), or None for a value without one."""
        ...
    def __repr__(self) -> str: ...
    def __eq__(self, other: object, /) -> bool: ...
    def __hash__(self) -> int: ...
    def __reduce__(self) -> tuple[Any, tuple[int]]:
        """Rebuild with ``from_raw(to_raw())``, for ``copy`` and ``pickle``."""
        ...


@final
class PropertyIdentifier:
    """BACnet property identifier enumeration (Clause 12).

    All named properties registered at runtime are listed below as class attributes
    matching the BACnet constant names.
    Use ``PropertyIdentifier.from_raw(n)`` for vendor-proprietary values.
    """

    # Common properties
    ACKED_TRANSITIONS: PropertyIdentifier
    ACK_REQUIRED: PropertyIdentifier
    ACTION: PropertyIdentifier
    ACTION_TEXT: PropertyIdentifier
    ACTIVE_TEXT: PropertyIdentifier
    ACTIVE_VT_SESSIONS: PropertyIdentifier
    ALARM_VALUE: PropertyIdentifier
    ALARM_VALUES: PropertyIdentifier
    ALL: PropertyIdentifier
    ALL_WRITES_SUCCESSFUL: PropertyIdentifier
    APDU_SEGMENT_TIMEOUT: PropertyIdentifier
    APDU_TIMEOUT: PropertyIdentifier
    APPLICATION_SOFTWARE_VERSION: PropertyIdentifier
    CHANGE_OF_STATE_COUNT: PropertyIdentifier
    CHANGE_OF_STATE_TIME: PropertyIdentifier
    NOTIFICATION_CLASS: PropertyIdentifier
    CONTROLLED_VARIABLE_REFERENCE: PropertyIdentifier
    COV_INCREMENT: PropertyIdentifier
    DATE_LIST: PropertyIdentifier
    DEADBAND: PropertyIdentifier
    DESCRIPTION: PropertyIdentifier
    DEVICE_ADDRESS_BINDING: PropertyIdentifier
    DEVICE_TYPE: PropertyIdentifier
    EFFECTIVE_PERIOD: PropertyIdentifier
    EVENT_ENABLE: PropertyIdentifier
    EVENT_STATE: PropertyIdentifier
    EVENT_TYPE: PropertyIdentifier
    EXCEPTION_SCHEDULE: PropertyIdentifier
    FEEDBACK_VALUE: PropertyIdentifier
    FILE_ACCESS_METHOD: PropertyIdentifier
    FILE_SIZE: PropertyIdentifier
    FILE_TYPE: PropertyIdentifier
    FIRMWARE_REVISION: PropertyIdentifier
    HIGH_LIMIT: PropertyIdentifier
    INACTIVE_TEXT: PropertyIdentifier
    IN_PROCESS: PropertyIdentifier
    LIMIT_ENABLE: PropertyIdentifier
    LIST_OF_GROUP_MEMBERS: PropertyIdentifier
    LIST_OF_OBJECT_PROPERTY_REFERENCES: PropertyIdentifier
    LOCAL_DATE: PropertyIdentifier
    LOCAL_TIME: PropertyIdentifier
    LOCATION: PropertyIdentifier
    LOW_LIMIT: PropertyIdentifier
    MAX_APDU_LENGTH_ACCEPTED: PropertyIdentifier
    MAX_INFO_FRAMES: PropertyIdentifier
    MAX_MANAGER: PropertyIdentifier
    MAX_PRES_VALUE: PropertyIdentifier
    MIN_PRES_VALUE: PropertyIdentifier
    MODEL_NAME: PropertyIdentifier
    NOTIFY_TYPE: PropertyIdentifier
    NUMBER_OF_APDU_RETRIES: PropertyIdentifier
    NUMBER_OF_STATES: PropertyIdentifier
    OBJECT_IDENTIFIER: PropertyIdentifier
    OBJECT_LIST: PropertyIdentifier
    OBJECT_NAME: PropertyIdentifier
    OBJECT_PROPERTY_REFERENCE: PropertyIdentifier
    OBJECT_TYPE: PropertyIdentifier
    OUT_OF_SERVICE: PropertyIdentifier
    OUTPUT_UNITS: PropertyIdentifier
    EVENT_PARAMETERS: PropertyIdentifier
    POLARITY: PropertyIdentifier
    PRESENT_VALUE: PropertyIdentifier
    PRIORITY: PropertyIdentifier
    PRIORITY_ARRAY: PropertyIdentifier
    PRIORITY_FOR_WRITING: PropertyIdentifier
    PROCESS_IDENTIFIER: PropertyIdentifier
    PROGRAM_CHANGE: PropertyIdentifier
    PROGRAM_STATE: PropertyIdentifier
    PROTOCOL_OBJECT_TYPES_SUPPORTED: PropertyIdentifier
    PROTOCOL_SERVICES_SUPPORTED: PropertyIdentifier
    PROTOCOL_VERSION: PropertyIdentifier
    RECIPIENT_LIST: PropertyIdentifier
    RELIABILITY: PropertyIdentifier
    RELINQUISH_DEFAULT: PropertyIdentifier
    RESOLUTION: PropertyIdentifier
    SEGMENTATION_SUPPORTED: PropertyIdentifier
    SETPOINT: PropertyIdentifier
    STATE_TEXT: PropertyIdentifier
    STATUS_FLAGS: PropertyIdentifier
    SYSTEM_STATUS: PropertyIdentifier
    TIME_DELAY: PropertyIdentifier
    UNITS: PropertyIdentifier
    UPDATE_INTERVAL: PropertyIdentifier
    UTC_OFFSET: PropertyIdentifier
    VENDOR_IDENTIFIER: PropertyIdentifier
    VENDOR_NAME: PropertyIdentifier
    WEEKLY_SCHEDULE: PropertyIdentifier
    BUFFER_SIZE: PropertyIdentifier
    COV_RESUBSCRIPTION_INTERVAL: PropertyIdentifier
    EVENT_TIME_STAMPS: PropertyIdentifier
    EVENT_MESSAGE_TEXTS: PropertyIdentifier
    EVENT_MESSAGE_TEXTS_CONFIG: PropertyIdentifier
    LOG_BUFFER: PropertyIdentifier
    LOG_DEVICE_OBJECT_PROPERTY: PropertyIdentifier
    ENABLE: PropertyIdentifier
    LOG_INTERVAL: PropertyIdentifier
    PROTOCOL_REVISION: PropertyIdentifier
    RECORD_COUNT: PropertyIdentifier
    START_TIME: PropertyIdentifier
    STOP_TIME: PropertyIdentifier
    STOP_WHEN_FULL: PropertyIdentifier
    TOTAL_RECORD_COUNT: PropertyIdentifier
    ACTIVE_COV_SUBSCRIPTIONS: PropertyIdentifier
    DATABASE_REVISION: PropertyIdentifier
    MAINTENANCE_REQUIRED: PropertyIdentifier
    MEMBER_OF: PropertyIdentifier
    MODE: PropertyIdentifier
    SILENCED: PropertyIdentifier
    TRACKING_VALUE: PropertyIdentifier
    ZONE_MEMBERS: PropertyIdentifier
    LIFE_SAFETY_ALARM_VALUES: PropertyIdentifier
    MAX_SEGMENTS_ACCEPTED: PropertyIdentifier
    PROFILE_NAME: PropertyIdentifier
    SCHEDULE_DEFAULT: PropertyIdentifier
    LOGGING_OBJECT: PropertyIdentifier
    LOGGING_TYPE: PropertyIdentifier
    ALIGN_INTERVALS: PropertyIdentifier
    INTERVAL_OFFSET: PropertyIdentifier
    LAST_RESTART_REASON: PropertyIdentifier
    TIME_OF_DEVICE_RESTART: PropertyIdentifier
    TIME_SYNCHRONIZATION_INTERVAL: PropertyIdentifier
    UTC_TIME_SYNCHRONIZATION_RECIPIENTS: PropertyIdentifier
    NODE_SUBTYPE: PropertyIdentifier
    NODE_TYPE: PropertyIdentifier
    STRUCTURED_OBJECT_LIST: PropertyIdentifier
    SUBORDINATE_LIST: PropertyIdentifier
    ACTUAL_SHED_LEVEL: PropertyIdentifier
    REQUESTED_SHED_LEVEL: PropertyIdentifier
    PROPERTY_LIST: PropertyIdentifier
    EVENT_DETECTION_ENABLE: PropertyIdentifier
    EVENT_ALGORITHM_INHIBIT: PropertyIdentifier
    EVENT_ALGORITHM_INHIBIT_REF: PropertyIdentifier
    TIME_DELAY_NORMAL: PropertyIdentifier
    RELIABILITY_EVALUATION_INHIBIT: PropertyIdentifier
    FAULT_TYPE: PropertyIdentifier
    CHANNEL_NUMBER: PropertyIdentifier
    CONTROL_GROUPS: PropertyIdentifier
    EXECUTION_DELAY: PropertyIdentifier
    NETWORK_NUMBER: PropertyIdentifier
    NETWORK_TYPE: PropertyIdentifier
    MAC_ADDRESS: PropertyIdentifier
    COMMAND_TIME_ARRAY: PropertyIdentifier
    CURRENT_COMMAND_PRIORITY: PropertyIdentifier
    LAST_COMMAND_TIME: PropertyIdentifier
    VALUE_SOURCE: PropertyIdentifier
    VALUE_SOURCE_ARRAY: PropertyIdentifier
    BACNET_IPV6_MODE: PropertyIdentifier
    TAGS: PropertyIdentifier
    PRESENT_STAGE: PropertyIdentifier
    STAGES: PropertyIdentifier
    STAGE_NAMES: PropertyIdentifier
    AUDIT_LEVEL: PropertyIdentifier
    DEVICE_UUID: PropertyIdentifier

    # Remaining registered properties
    ARCHIVE: PropertyIdentifier
    BIAS: PropertyIdentifier
    CONTROLLED_VARIABLE_UNITS: PropertyIdentifier
    CONTROLLED_VARIABLE_VALUE: PropertyIdentifier
    DAYLIGHT_SAVINGS_STATUS: PropertyIdentifier
    DERIVATIVE_CONSTANT: PropertyIdentifier
    DERIVATIVE_CONSTANT_UNITS: PropertyIdentifier
    DESCRIPTION_OF_HALT: PropertyIdentifier
    ELAPSED_ACTIVE_TIME: PropertyIdentifier
    ERROR_LIMIT: PropertyIdentifier
    FAULT_VALUES: PropertyIdentifier
    INSTANCE_OF: PropertyIdentifier
    INTEGRAL_CONSTANT: PropertyIdentifier
    INTEGRAL_CONSTANT_UNITS: PropertyIdentifier
    ISSUE_CONFIRMED_NOTIFICATIONS: PropertyIdentifier
    MANIPULATED_VARIABLE_REFERENCE: PropertyIdentifier
    MAXIMUM_OUTPUT: PropertyIdentifier
    MINIMUM_OFF_TIME: PropertyIdentifier
    MINIMUM_ON_TIME: PropertyIdentifier
    MINIMUM_OUTPUT: PropertyIdentifier
    MODIFICATION_DATE: PropertyIdentifier
    OPTIONAL: PropertyIdentifier
    PROGRAM_LOCATION: PropertyIdentifier
    PROPORTIONAL_CONSTANT: PropertyIdentifier
    PROPORTIONAL_CONSTANT_UNITS: PropertyIdentifier
    READ_ONLY: PropertyIdentifier
    REASON_FOR_HALT: PropertyIdentifier
    REQUIRED: PropertyIdentifier
    SETPOINT_REFERENCE: PropertyIdentifier
    TIME_OF_ACTIVE_TIME_RESET: PropertyIdentifier
    TIME_OF_STATE_COUNT_RESET: PropertyIdentifier
    TIME_SYNCHRONIZATION_RECIPIENTS: PropertyIdentifier
    VT_CLASSES_SUPPORTED: PropertyIdentifier
    ATTEMPTED_SAMPLES: PropertyIdentifier
    AVERAGE_VALUE: PropertyIdentifier
    CLIENT_COV_INCREMENT: PropertyIdentifier
    MAXIMUM_VALUE: PropertyIdentifier
    MINIMUM_VALUE: PropertyIdentifier
    NOTIFICATION_THRESHOLD: PropertyIdentifier
    RECORDS_SINCE_NOTIFICATION: PropertyIdentifier
    VALID_SAMPLES: PropertyIdentifier
    WINDOW_INTERVAL: PropertyIdentifier
    WINDOW_SAMPLES: PropertyIdentifier
    MAXIMUM_VALUE_TIMESTAMP: PropertyIdentifier
    MINIMUM_VALUE_TIMESTAMP: PropertyIdentifier
    VARIANCE_VALUE: PropertyIdentifier
    BACKUP_FAILURE_TIMEOUT: PropertyIdentifier
    CONFIGURATION_FILES: PropertyIdentifier
    DIRECT_READING: PropertyIdentifier
    LAST_RESTORE_TIME: PropertyIdentifier
    OPERATION_EXPECTED: PropertyIdentifier
    SETTING: PropertyIdentifier
    AUTO_SUBORDINATE_DISCOVERY: PropertyIdentifier
    MANUAL_SUBORDINATE_ADDRESS_BINDING: PropertyIdentifier
    SUBORDINATE_ADDRESS_BINDING: PropertyIdentifier
    SUBORDINATE_PROXY_ENABLE: PropertyIdentifier
    LAST_NOTIFY_RECORD: PropertyIdentifier
    ACCEPTED_MODES: PropertyIdentifier
    ADJUST_VALUE: PropertyIdentifier
    COUNT: PropertyIdentifier
    COUNT_BEFORE_CHANGE: PropertyIdentifier
    COUNT_CHANGE_TIME: PropertyIdentifier
    COV_PERIOD: PropertyIdentifier
    INPUT_REFERENCE: PropertyIdentifier
    LIMIT_MONITORING_INTERVAL: PropertyIdentifier
    LOGGING_RECORD: PropertyIdentifier
    PRESCALE: PropertyIdentifier
    PULSE_RATE: PropertyIdentifier
    SCALE: PropertyIdentifier
    SCALE_FACTOR: PropertyIdentifier
    UPDATE_TIME: PropertyIdentifier
    VALUE_BEFORE_CHANGE: PropertyIdentifier
    VALUE_SET: PropertyIdentifier
    VALUE_CHANGE_TIME: PropertyIdentifier
    RESTART_NOTIFICATION_RECIPIENTS: PropertyIdentifier
    TRIGGER: PropertyIdentifier
    SUBORDINATE_ANNOTATIONS: PropertyIdentifier
    DUTY_WINDOW: PropertyIdentifier
    EXPECTED_SHED_LEVEL: PropertyIdentifier
    FULL_DUTY_BASELINE: PropertyIdentifier
    SHED_DURATION: PropertyIdentifier
    SHED_LEVEL_DESCRIPTIONS: PropertyIdentifier
    SHED_LEVELS: PropertyIdentifier
    STATE_DESCRIPTION: PropertyIdentifier
    DOOR_ALARM_STATE: PropertyIdentifier
    DOOR_EXTENDED_PULSE_TIME: PropertyIdentifier
    DOOR_MEMBERS: PropertyIdentifier
    DOOR_OPEN_TOO_LONG_TIME: PropertyIdentifier
    DOOR_PULSE_TIME: PropertyIdentifier
    DOOR_STATUS: PropertyIdentifier
    DOOR_UNLOCK_DELAY_TIME: PropertyIdentifier
    LOCK_STATUS: PropertyIdentifier
    MASKED_ALARM_VALUES: PropertyIdentifier
    SECURED_STATUS: PropertyIdentifier
    ABSENTEE_LIMIT: PropertyIdentifier
    ACCESS_ALARM_EVENTS: PropertyIdentifier
    ACCESS_DOORS: PropertyIdentifier
    ACCESS_EVENT: PropertyIdentifier
    ACCESS_EVENT_AUTHENTICATION_FACTOR: PropertyIdentifier
    ACCESS_EVENT_CREDENTIAL: PropertyIdentifier
    ACCESS_EVENT_TIME: PropertyIdentifier
    ACCESS_TRANSACTION_EVENTS: PropertyIdentifier
    ACCOMPANIMENT: PropertyIdentifier
    ACCOMPANIMENT_TIME: PropertyIdentifier
    ACTIVATION_TIME: PropertyIdentifier
    ACTIVE_AUTHENTICATION_POLICY: PropertyIdentifier
    ASSIGNED_ACCESS_RIGHTS: PropertyIdentifier
    AUTHENTICATION_FACTORS: PropertyIdentifier
    AUTHENTICATION_POLICY_LIST: PropertyIdentifier
    AUTHENTICATION_POLICY_NAMES: PropertyIdentifier
    AUTHENTICATION_STATUS: PropertyIdentifier
    AUTHORIZATION_MODE: PropertyIdentifier
    BELONGS_TO: PropertyIdentifier
    CREDENTIAL_DISABLE: PropertyIdentifier
    CREDENTIAL_STATUS: PropertyIdentifier
    CREDENTIALS: PropertyIdentifier
    CREDENTIALS_IN_ZONE: PropertyIdentifier
    DAYS_REMAINING: PropertyIdentifier
    ENTRY_POINTS: PropertyIdentifier
    EXIT_POINTS: PropertyIdentifier
    EXPIRATION_TIME: PropertyIdentifier
    EXTENDED_TIME_ENABLE: PropertyIdentifier
    FAILED_ATTEMPT_EVENTS: PropertyIdentifier
    FAILED_ATTEMPTS: PropertyIdentifier
    FAILED_ATTEMPTS_TIME: PropertyIdentifier
    LAST_ACCESS_EVENT: PropertyIdentifier
    LAST_ACCESS_POINT: PropertyIdentifier
    LAST_CREDENTIAL_ADDED: PropertyIdentifier
    LAST_CREDENTIAL_ADDED_TIME: PropertyIdentifier
    LAST_CREDENTIAL_REMOVED: PropertyIdentifier
    LAST_CREDENTIAL_REMOVED_TIME: PropertyIdentifier
    LAST_USE_TIME: PropertyIdentifier
    LOCKOUT: PropertyIdentifier
    LOCKOUT_RELINQUISH_TIME: PropertyIdentifier
    MAX_FAILED_ATTEMPTS: PropertyIdentifier
    MEMBERS: PropertyIdentifier
    MUSTER_POINT: PropertyIdentifier
    NEGATIVE_ACCESS_RULES: PropertyIdentifier
    NUMBER_OF_AUTHENTICATION_POLICIES: PropertyIdentifier
    OCCUPANCY_COUNT: PropertyIdentifier
    OCCUPANCY_COUNT_ADJUST: PropertyIdentifier
    OCCUPANCY_COUNT_ENABLE: PropertyIdentifier
    OCCUPANCY_LOWER_LIMIT: PropertyIdentifier
    OCCUPANCY_LOWER_LIMIT_ENFORCED: PropertyIdentifier
    OCCUPANCY_STATE: PropertyIdentifier
    OCCUPANCY_UPPER_LIMIT: PropertyIdentifier
    OCCUPANCY_UPPER_LIMIT_ENFORCED: PropertyIdentifier
    PASSBACK_MODE: PropertyIdentifier
    PASSBACK_TIMEOUT: PropertyIdentifier
    POSITIVE_ACCESS_RULES: PropertyIdentifier
    REASON_FOR_DISABLE: PropertyIdentifier
    SUPPORTED_FORMATS: PropertyIdentifier
    SUPPORTED_FORMAT_CLASSES: PropertyIdentifier
    THREAT_AUTHORITY: PropertyIdentifier
    THREAT_LEVEL: PropertyIdentifier
    TRACE_FLAG: PropertyIdentifier
    TRANSACTION_NOTIFICATION_CLASS: PropertyIdentifier
    USER_EXTERNAL_IDENTIFIER: PropertyIdentifier
    USER_INFORMATION_REFERENCE: PropertyIdentifier
    USER_NAME: PropertyIdentifier
    USER_TYPE: PropertyIdentifier
    USES_REMAINING: PropertyIdentifier
    ZONE_FROM: PropertyIdentifier
    ZONE_TO: PropertyIdentifier
    ACCESS_EVENT_TAG: PropertyIdentifier
    GLOBAL_IDENTIFIER: PropertyIdentifier
    VERIFICATION_TIME: PropertyIdentifier
    BASE_DEVICE_SECURITY_POLICY: PropertyIdentifier
    DISTRIBUTION_KEY_REVISION: PropertyIdentifier
    DO_NOT_HIDE: PropertyIdentifier
    KEY_SETS: PropertyIdentifier
    LAST_KEY_SERVER: PropertyIdentifier
    NETWORK_ACCESS_SECURITY_POLICIES: PropertyIdentifier
    PACKET_REORDER_TIME: PropertyIdentifier
    SECURITY_PDU_TIMEOUT: PropertyIdentifier
    SECURITY_TIME_WINDOW: PropertyIdentifier
    SUPPORTED_SECURITY_ALGORITHMS: PropertyIdentifier
    UPDATE_KEY_SET_TIMEOUT: PropertyIdentifier
    BACKUP_AND_RESTORE_STATE: PropertyIdentifier
    BACKUP_PREPARATION_TIME: PropertyIdentifier
    RESTORE_COMPLETION_TIME: PropertyIdentifier
    RESTORE_PREPARATION_TIME: PropertyIdentifier
    BIT_MASK: PropertyIdentifier
    BIT_TEXT: PropertyIdentifier
    IS_UTC: PropertyIdentifier
    GROUP_MEMBERS: PropertyIdentifier
    GROUP_MEMBER_NAMES: PropertyIdentifier
    MEMBER_STATUS_FLAGS: PropertyIdentifier
    REQUESTED_UPDATE_INTERVAL: PropertyIdentifier
    COVU_PERIOD: PropertyIdentifier
    COVU_RECIPIENTS: PropertyIdentifier
    FAULT_PARAMETERS: PropertyIdentifier
    LOCAL_FORWARDING_ONLY: PropertyIdentifier
    PROCESS_IDENTIFIER_FILTER: PropertyIdentifier
    SUBSCRIBED_RECIPIENTS: PropertyIdentifier
    PORT_FILTER: PropertyIdentifier
    AUTHORIZATION_EXEMPTIONS: PropertyIdentifier
    ALLOW_GROUP_DELAY_INHIBIT: PropertyIdentifier
    LAST_PRIORITY: PropertyIdentifier
    WRITE_STATUS: PropertyIdentifier
    SERIAL_NUMBER: PropertyIdentifier
    BLINK_WARN_ENABLE: PropertyIdentifier
    DEFAULT_FADE_TIME: PropertyIdentifier
    DEFAULT_RAMP_RATE: PropertyIdentifier
    DEFAULT_STEP_INCREMENT: PropertyIdentifier
    EGRESS_TIME: PropertyIdentifier
    IN_PROGRESS: PropertyIdentifier
    INSTANTANEOUS_POWER: PropertyIdentifier
    LIGHTING_COMMAND: PropertyIdentifier
    LIGHTING_COMMAND_DEFAULT_PRIORITY: PropertyIdentifier
    MAX_ACTUAL_VALUE: PropertyIdentifier
    MIN_ACTUAL_VALUE: PropertyIdentifier
    POWER: PropertyIdentifier
    TRANSITION: PropertyIdentifier
    EGRESS_ACTIVE: PropertyIdentifier
    INTERFACE_VALUE: PropertyIdentifier
    FAULT_HIGH_LIMIT: PropertyIdentifier
    FAULT_LOW_LIMIT: PropertyIdentifier
    LOW_DIFF_LIMIT: PropertyIdentifier
    STRIKE_COUNT: PropertyIdentifier
    TIME_OF_STRIKE_COUNT_RESET: PropertyIdentifier
    DEFAULT_TIMEOUT: PropertyIdentifier
    INITIAL_TIMEOUT: PropertyIdentifier
    LAST_STATE_CHANGE: PropertyIdentifier
    STATE_CHANGE_VALUES: PropertyIdentifier
    TIMER_RUNNING: PropertyIdentifier
    TIMER_STATE: PropertyIdentifier
    APDU_LENGTH: PropertyIdentifier
    IP_ADDRESS: PropertyIdentifier
    IP_DEFAULT_GATEWAY: PropertyIdentifier
    IP_DHCP_ENABLE: PropertyIdentifier
    IP_DHCP_LEASE_TIME: PropertyIdentifier
    IP_DHCP_LEASE_TIME_REMAINING: PropertyIdentifier
    IP_DHCP_SERVER: PropertyIdentifier
    IP_DNS_SERVER: PropertyIdentifier
    BACNET_IP_GLOBAL_ADDRESS: PropertyIdentifier
    BACNET_IP_MODE: PropertyIdentifier
    BACNET_IP_MULTICAST_ADDRESS: PropertyIdentifier
    BACNET_IP_NAT_TRAVERSAL: PropertyIdentifier
    IP_SUBNET_MASK: PropertyIdentifier
    BACNET_IP_UDP_PORT: PropertyIdentifier
    BBMD_ACCEPT_FD_REGISTRATIONS: PropertyIdentifier
    BBMD_BROADCAST_DISTRIBUTION_TABLE: PropertyIdentifier
    BBMD_FOREIGN_DEVICE_TABLE: PropertyIdentifier
    CHANGES_PENDING: PropertyIdentifier
    COMMAND: PropertyIdentifier
    FD_BBMD_ADDRESS: PropertyIdentifier
    FD_SUBSCRIPTION_LIFETIME: PropertyIdentifier
    LINK_SPEED: PropertyIdentifier
    LINK_SPEEDS: PropertyIdentifier
    LINK_SPEED_AUTONEGOTIATE: PropertyIdentifier
    NETWORK_INTERFACE_NAME: PropertyIdentifier
    NETWORK_NUMBER_QUALITY: PropertyIdentifier
    ROUTING_TABLE: PropertyIdentifier
    VIRTUAL_MAC_ADDRESS_TABLE: PropertyIdentifier
    IPV6_ADDRESS: PropertyIdentifier
    IPV6_PREFIX_LENGTH: PropertyIdentifier
    BACNET_IPV6_UDP_PORT: PropertyIdentifier
    IPV6_DEFAULT_GATEWAY: PropertyIdentifier
    BACNET_IPV6_MULTICAST_ADDRESS: PropertyIdentifier
    IPV6_DNS_SERVER: PropertyIdentifier
    IPV6_AUTO_ADDRESSING_ENABLE: PropertyIdentifier
    IPV6_DHCP_LEASE_TIME: PropertyIdentifier
    IPV6_DHCP_LEASE_TIME_REMAINING: PropertyIdentifier
    IPV6_DHCP_SERVER: PropertyIdentifier
    IPV6_ZONE_INDEX: PropertyIdentifier
    ASSIGNED_LANDING_CALLS: PropertyIdentifier
    CAR_ASSIGNED_DIRECTION: PropertyIdentifier
    CAR_DOOR_COMMAND: PropertyIdentifier
    CAR_DOOR_STATUS: PropertyIdentifier
    CAR_DOOR_TEXT: PropertyIdentifier
    CAR_DOOR_ZONE: PropertyIdentifier
    CAR_DRIVE_STATUS: PropertyIdentifier
    CAR_LOAD: PropertyIdentifier
    CAR_LOAD_UNITS: PropertyIdentifier
    CAR_MODE: PropertyIdentifier
    CAR_MOVING_DIRECTION: PropertyIdentifier
    CAR_POSITION: PropertyIdentifier
    ELEVATOR_GROUP: PropertyIdentifier
    ENERGY_METER: PropertyIdentifier
    ENERGY_METER_REF: PropertyIdentifier
    ESCALATOR_MODE: PropertyIdentifier
    FAULT_SIGNALS: PropertyIdentifier
    FLOOR_TEXT: PropertyIdentifier
    GROUP_ID: PropertyIdentifier
    GROUP_MODE: PropertyIdentifier
    HIGHER_DECK: PropertyIdentifier
    INSTALLATION_ID: PropertyIdentifier
    LANDING_CALLS: PropertyIdentifier
    LANDING_CALL_CONTROL: PropertyIdentifier
    LANDING_DOOR_STATUS: PropertyIdentifier
    LOWER_DECK: PropertyIdentifier
    MACHINE_ROOM_ID: PropertyIdentifier
    MAKING_CAR_CALL: PropertyIdentifier
    NEXT_STOPPING_FLOOR: PropertyIdentifier
    OPERATION_DIRECTION: PropertyIdentifier
    PASSENGER_ALARM: PropertyIdentifier
    POWER_MODE: PropertyIdentifier
    REGISTERED_CAR_CALL: PropertyIdentifier
    ACTIVE_COV_MULTIPLE_SUBSCRIPTIONS: PropertyIdentifier
    PROTOCOL_LEVEL: PropertyIdentifier
    REFERENCE_PORT: PropertyIdentifier
    DEPLOYED_PROFILE_LOCATION: PropertyIdentifier
    PROFILE_LOCATION: PropertyIdentifier
    SUBORDINATE_NODE_TYPES: PropertyIdentifier
    SUBORDINATE_TAGS: PropertyIdentifier
    SUBORDINATE_RELATIONSHIPS: PropertyIdentifier
    DEFAULT_SUBORDINATE_RELATIONSHIP: PropertyIdentifier
    REPRESENTS: PropertyIdentifier
    DEFAULT_PRESENT_VALUE: PropertyIdentifier
    TARGET_REFERENCES: PropertyIdentifier
    AUDIT_SOURCE_REPORTER: PropertyIdentifier
    AUDIT_NOTIFICATION_RECIPIENT: PropertyIdentifier
    AUDIT_PRIORITY_FILTER: PropertyIdentifier
    AUDITABLE_OPERATIONS: PropertyIdentifier
    DELETE_ON_FORWARD: PropertyIdentifier
    MAXIMUM_SEND_DELAY: PropertyIdentifier
    MONITORED_OBJECTS: PropertyIdentifier
    SEND_NOW: PropertyIdentifier
    FLOOR_NUMBER: PropertyIdentifier
    ADDITIONAL_REFERENCE_PORTS: PropertyIdentifier
    CERTIFICATE_SIGNING_REQUEST_FILE: PropertyIdentifier
    COMMAND_VALIDATION_RESULT: PropertyIdentifier
    ISSUER_CERTIFICATE_FILES: PropertyIdentifier
    MAX_BVLC_LENGTH_ACCEPTED: PropertyIdentifier
    MAX_NPDU_LENGTH_ACCEPTED: PropertyIdentifier
    OPERATIONAL_CERTIFICATE_FILE: PropertyIdentifier
    CURRENT_HEALTH: PropertyIdentifier
    SC_CONNECT_WAIT_TIMEOUT: PropertyIdentifier
    SC_DIRECT_CONNECT_ACCEPT_ENABLE: PropertyIdentifier
    SC_DIRECT_CONNECT_ACCEPT_URIS: PropertyIdentifier
    SC_DIRECT_CONNECT_BINDING: PropertyIdentifier
    SC_DIRECT_CONNECT_CONNECTION_STATUS: PropertyIdentifier
    SC_DIRECT_CONNECT_INITIATE_ENABLE: PropertyIdentifier
    SC_DISCONNECT_WAIT_TIMEOUT: PropertyIdentifier
    SC_FAILED_CONNECTION_REQUESTS: PropertyIdentifier
    SC_FAILOVER_HUB_CONNECTION_STATUS: PropertyIdentifier
    SC_FAILOVER_HUB_URI: PropertyIdentifier
    SC_HUB_CONNECTOR_STATE: PropertyIdentifier
    SC_HUB_FUNCTION_ACCEPT_URIS: PropertyIdentifier
    SC_HUB_FUNCTION_BINDING: PropertyIdentifier
    SC_HUB_FUNCTION_CONNECTION_STATUS: PropertyIdentifier
    SC_HUB_FUNCTION_ENABLE: PropertyIdentifier
    SC_HEARTBEAT_TIMEOUT: PropertyIdentifier
    SC_PRIMARY_HUB_CONNECTION_STATUS: PropertyIdentifier
    SC_PRIMARY_HUB_URI: PropertyIdentifier
    SC_MAXIMUM_RECONNECT_TIME: PropertyIdentifier
    SC_MINIMUM_RECONNECT_TIME: PropertyIdentifier
    COLOR_OVERRIDE: PropertyIdentifier
    COLOR_REFERENCE: PropertyIdentifier
    DEFAULT_COLOR: PropertyIdentifier
    DEFAULT_COLOR_TEMPERATURE: PropertyIdentifier
    OVERRIDE_COLOR_REFERENCE: PropertyIdentifier
    WRITE_EVERY_SCHEDULED_ACTION: PropertyIdentifier
    COLOR_COMMAND: PropertyIdentifier
    HIGH_END_TRIM: PropertyIdentifier
    LOW_END_TRIM: PropertyIdentifier
    TRIM_FADE_TIME: PropertyIdentifier
    DEVICE_ADDRESS_PROXY_ENABLE: PropertyIdentifier
    DEVICE_ADDRESS_PROXY_TABLE: PropertyIdentifier
    DEVICE_ADDRESS_PROXY_TIMEOUT: PropertyIdentifier
    DEFAULT_ON_VALUE: PropertyIdentifier
    LAST_ON_VALUE: PropertyIdentifier
    AUTHORIZATION_CACHE: PropertyIdentifier
    AUTHORIZATION_GROUPS: PropertyIdentifier
    AUTHORIZATION_POLICY: PropertyIdentifier
    AUTHORIZATION_SCOPE: PropertyIdentifier
    AUTHORIZATION_SERVER: PropertyIdentifier
    AUTHORIZATION_STATUS: PropertyIdentifier
    MAX_PROXIED_I_AMS_PER_SECOND: PropertyIdentifier

    @staticmethod
    def from_raw(value: int) -> PropertyIdentifier: ...
    def to_raw(self) -> int: ...
    @property
    def name(self) -> str | None:
        """The constant's name (``"ACKED_TRANSITIONS"``), or None for a value without one."""
        ...
    def __repr__(self) -> str: ...
    def __eq__(self, other: object, /) -> bool: ...
    def __hash__(self) -> int: ...
    def __reduce__(self) -> tuple[Any, tuple[int]]:
        """Rebuild with ``from_raw(to_raw())``, for ``copy`` and ``pickle``."""
        ...


class ErrorClass(enum.IntEnum):
    """BACnet error class enumeration (Clause 18).

    An ``enum.IntEnum`` (#1816): members are ints, compare equal to their
    numbers and hash like them, so an int works wherever a member does. A
    value without a name (a proprietary or unknown one) is a pseudo-member:
    ``ErrorClass(1000)`` and ``ErrorClass.from_raw(1000)`` both give one, equal to
    1000, with ``name`` None and repr ``ErrorClass(1000)``. A number outside
    0 to 65535 raises ValueError.
    """

    DEVICE = 0
    OBJECT = 1
    PROPERTY = 2
    RESOURCES = 3
    SECURITY = 4
    SERVICES = 5
    VT = 6
    COMMUNICATION = 7

    @classmethod
    def from_raw(cls, value: int) -> ErrorClass:
        """The member for ``value``; a pseudo-member when it has no name."""
        ...
    def to_raw(self) -> int:
        """The raw integer value."""
        ...


class ErrorCode(enum.IntEnum):
    """BACnet error code enumeration (Clause 18).

    An ``enum.IntEnum`` (#1816): members are ints, compare equal to their
    numbers and hash like them, so an int works wherever a member does. A
    value without a name (a proprietary or unknown one) is a pseudo-member:
    ``ErrorCode(1000)`` and ``ErrorCode.from_raw(1000)`` both give one, equal to
    1000, with ``name`` None and repr ``ErrorCode(1000)``. A number outside
    0 to 65535 raises ValueError.
    """

    OTHER = 0
    AUTHENTICATION_FAILED = 1
    CONFIGURATION_IN_PROGRESS = 2
    DEVICE_BUSY = 3
    DYNAMIC_CREATION_NOT_SUPPORTED = 4
    FILE_ACCESS_DENIED = 5
    INCOMPATIBLE_SECURITY_LEVELS = 6
    INCONSISTENT_PARAMETERS = 7
    INCONSISTENT_SELECTION_CRITERION = 8
    INVALID_DATA_TYPE = 9
    INVALID_FILE_ACCESS_METHOD = 10
    INVALID_FILE_START_POSITION = 11
    INVALID_OPERATOR_NAME = 12
    INVALID_PARAMETER_DATA_TYPE = 13
    INVALID_TIMESTAMP = 14
    KEY_GENERATION_ERROR = 15
    MISSING_REQUIRED_PARAMETER = 16
    NO_OBJECTS_OF_SPECIFIED_TYPE = 17
    NO_SPACE_FOR_OBJECT = 18
    NO_SPACE_TO_ADD_LIST_ELEMENT = 19
    NO_SPACE_TO_WRITE_PROPERTY = 20
    NO_VT_SESSIONS_AVAILABLE = 21
    PROPERTY_IS_NOT_A_LIST = 22
    OBJECT_DELETION_NOT_PERMITTED = 23
    OBJECT_IDENTIFIER_ALREADY_EXISTS = 24
    OPERATIONAL_PROBLEM = 25
    PASSWORD_FAILURE = 26
    READ_ACCESS_DENIED = 27
    SECURITY_NOT_SUPPORTED = 28
    SERVICE_REQUEST_DENIED = 29
    TIMEOUT = 30
    UNKNOWN_OBJECT = 31
    UNKNOWN_PROPERTY = 32
    UNKNOWN_VT_CLASS = 34
    UNKNOWN_VT_SESSION = 35
    UNSUPPORTED_OBJECT_TYPE = 36
    VALUE_OUT_OF_RANGE = 37
    VT_SESSION_ALREADY_CLOSED = 38
    VT_SESSION_TERMINATION_FAILURE = 39
    WRITE_ACCESS_DENIED = 40
    CHARACTER_SET_NOT_SUPPORTED = 41
    INVALID_ARRAY_INDEX = 42
    COV_SUBSCRIPTION_FAILED = 43
    NOT_COV_PROPERTY = 44
    OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED = 45
    INVALID_CONFIGURATION_DATA = 46
    DATATYPE_NOT_SUPPORTED = 47
    DUPLICATE_NAME = 48
    DUPLICATE_OBJECT_ID = 49
    PROPERTY_IS_NOT_AN_ARRAY = 50
    ABORT_BUFFER_OVERFLOW = 51
    ABORT_INVALID_APDU_IN_THIS_STATE = 52
    ABORT_PREEMPTED_BY_HIGHER_PRIORITY_TASK = 53
    ABORT_SEGMENTATION_NOT_SUPPORTED = 54
    ABORT_PROPRIETARY = 55
    ABORT_OTHER = 56
    INVALID_TAG = 57
    NETWORK_DOWN = 58
    REJECT_BUFFER_OVERFLOW = 59
    REJECT_INCONSISTENT_PARAMETERS = 60
    REJECT_INVALID_PARAMETER_DATA_TYPE = 61
    REJECT_INVALID_TAG = 62
    REJECT_MISSING_REQUIRED_PARAMETER = 63
    REJECT_PARAMETER_OUT_OF_RANGE = 64
    REJECT_TOO_MANY_ARGUMENTS = 65
    REJECT_UNDEFINED_ENUMERATION = 66
    REJECT_UNRECOGNIZED_SERVICE = 67
    REJECT_PROPRIETARY = 68
    REJECT_OTHER = 69
    UNKNOWN_DEVICE = 70
    UNKNOWN_ROUTE = 71
    VALUE_NOT_INITIALIZED = 72
    INVALID_EVENT_STATE = 73
    NO_ALARM_CONFIGURED = 74
    LOG_BUFFER_FULL = 75
    LOGGED_VALUE_PURGED = 76
    NO_PROPERTY_SPECIFIED = 77
    NOT_CONFIGURED_FOR_TRIGGERED_LOGGING = 78
    UNKNOWN_SUBSCRIPTION = 79
    PARAMETER_OUT_OF_RANGE = 80
    LIST_ELEMENT_NOT_FOUND = 81
    BUSY = 82
    COMMUNICATION_DISABLED = 83
    SUCCESS = 84
    ACCESS_DENIED = 85
    BAD_DESTINATION_ADDRESS = 86
    BAD_DESTINATION_DEVICE_ID = 87
    BAD_SIGNATURE = 88
    BAD_SOURCE_ADDRESS = 89
    BAD_TIMESTAMP = 90
    CANNOT_USE_KEY = 91
    CANNOT_VERIFY_MESSAGE_ID = 92
    CORRECT_KEY_REVISION = 93
    DESTINATION_DEVICE_ID_REQUIRED = 94
    DUPLICATE_MESSAGE = 95
    ENCRYPTION_NOT_CONFIGURED = 96
    ENCRYPTION_REQUIRED = 97
    INCORRECT_KEY = 98
    INVALID_KEY_DATA = 99
    KEY_UPDATE_IN_PROGRESS = 100
    MALFORMED_MESSAGE = 101
    NOT_KEY_SERVER = 102
    SECURITY_NOT_CONFIGURED = 103
    SOURCE_SECURITY_REQUIRED = 104
    TOO_MANY_KEYS = 105
    UNKNOWN_AUTHENTICATION_TYPE = 106
    UNKNOWN_KEY = 107
    UNKNOWN_KEY_REVISION = 108
    UNKNOWN_SOURCE_MESSAGE = 109
    NOT_ROUTER_TO_DNET = 110
    ROUTER_BUSY = 111
    UNKNOWN_NETWORK_MESSAGE = 112
    MESSAGE_TOO_LONG = 113
    SECURITY_ERROR = 114
    ADDRESSING_ERROR = 115
    WRITE_BDT_FAILED = 116
    READ_BDT_FAILED = 117
    REGISTER_FOREIGN_DEVICE_FAILED = 118
    READ_FDT_FAILED = 119
    DELETE_FDT_ENTRY_FAILED = 120
    DISTRIBUTE_BROADCAST_FAILED = 121
    UNKNOWN_FILE_SIZE = 122
    ABORT_APDU_TOO_LONG = 123
    ABORT_APPLICATION_EXCEEDED_REPLY_TIME = 124
    ABORT_OUT_OF_RESOURCES = 125
    ABORT_TSM_TIMEOUT = 126
    ABORT_WINDOW_SIZE_OUT_OF_RANGE = 127
    FILE_FULL = 128
    INCONSISTENT_CONFIGURATION = 129
    INCONSISTENT_OBJECT_TYPE = 130
    INTERNAL_ERROR = 131
    NOT_CONFIGURED = 132
    OUT_OF_MEMORY = 133
    VALUE_TOO_LONG = 134
    ABORT_INSUFFICIENT_SECURITY = 135
    ABORT_SECURITY_ERROR = 136
    DUPLICATE_ENTRY = 137
    INVALID_VALUE_IN_THIS_STATE = 138
    INVALID_OPERATION_IN_THIS_STATE = 139
    LIST_ITEM_NOT_NUMBERED = 140
    LIST_ITEM_NOT_TIMESTAMPED = 141
    INVALID_DATA_ENCODING = 142
    BVLC_FUNCTION_UNKNOWN = 143
    BVLC_PROPRIETARY_FUNCTION_UNKNOWN = 144
    HEADER_ENCODING_ERROR = 145
    HEADER_NOT_UNDERSTOOD = 146
    MESSAGE_INCOMPLETE = 147
    NOT_A_BACNET_SC_HUB = 148
    PAYLOAD_EXPECTED = 149
    UNEXPECTED_DATA = 150
    NODE_DUPLICATE_VMAC = 151
    HTTP_UNEXPECTED_RESPONSE_CODE = 152
    HTTP_NO_UPGRADE = 153
    HTTP_RESOURCE_NOT_LOCAL = 154
    HTTP_PROXY_AUTHENTICATION_FAILED = 155
    HTTP_RESPONSE_TIMEOUT = 156
    HTTP_RESPONSE_SYNTAX_ERROR = 157
    HTTP_RESPONSE_VALUE_ERROR = 158
    HTTP_RESPONSE_MISSING_HEADER = 159
    HTTP_WEBSOCKET_HEADER_ERROR = 160
    HTTP_UPGRADE_REQUIRED = 161
    HTTP_UPGRADE_ERROR = 162
    HTTP_TEMPORARY_UNAVAILABLE = 163
    HTTP_NOT_A_SERVER = 164
    HTTP_ERROR = 165
    WEBSOCKET_SCHEME_NOT_SUPPORTED = 166
    WEBSOCKET_UNKNOWN_CONTROL_MESSAGE = 167
    WEBSOCKET_CLOSE_ERROR = 168
    WEBSOCKET_CLOSED_BY_PEER = 169
    WEBSOCKET_ENDPOINT_LEAVES = 170
    WEBSOCKET_PROTOCOL_ERROR = 171
    WEBSOCKET_DATA_NOT_ACCEPTED = 172
    WEBSOCKET_CLOSED_ABNORMALLY = 173
    WEBSOCKET_DATA_INCONSISTENT = 174
    WEBSOCKET_DATA_AGAINST_POLICY = 175
    WEBSOCKET_FRAME_TOO_LONG = 176
    WEBSOCKET_EXTENSION_MISSING = 177
    WEBSOCKET_REQUEST_UNAVAILABLE = 178
    WEBSOCKET_ERROR = 179
    TLS_CLIENT_CERTIFICATE_ERROR = 180
    TLS_SERVER_CERTIFICATE_ERROR = 181
    TLS_CLIENT_AUTHENTICATION_FAILED = 182
    TLS_SERVER_AUTHENTICATION_FAILED = 183
    TLS_CLIENT_CERTIFICATE_EXPIRED = 184
    TLS_SERVER_CERTIFICATE_EXPIRED = 185
    TLS_CLIENT_CERTIFICATE_REVOKED = 186
    TLS_SERVER_CERTIFICATE_REVOKED = 187
    TLS_ERROR = 188
    DNS_UNAVAILABLE = 189
    DNS_NAME_RESOLUTION_FAILED = 190
    DNS_RESOLVER_FAILURE = 191
    DNS_ERROR = 192
    TCP_CONNECT_TIMEOUT = 193
    TCP_CONNECTION_REFUSED = 194
    TCP_CLOSED_BY_LOCAL = 195
    TCP_CLOSED_OTHER = 196
    TCP_ERROR = 197
    IP_ADDRESS_NOT_REACHABLE = 198
    IP_ERROR = 199
    CERTIFICATE_EXPIRED = 200
    CERTIFICATE_INVALID = 201
    CERTIFICATE_MALFORMED = 202
    CERTIFICATE_REVOKED = 203
    UNKNOWN_CERTIFICATE_KEY = 204
    REFERENCED_PORT_IN_ERROR = 205
    NOT_ENABLED = 206
    ADJUST_SCOPE_REQUIRED = 207
    AUTH_SCOPE_REQUIRED = 208
    BIND_SCOPE_REQUIRED = 209
    CONFIG_SCOPE_REQUIRED = 210
    CONTROL_SCOPE_REQUIRED = 211
    EXTENDED_SCOPE_REQUIRED = 212
    INCORRECT_CLIENT = 213
    INSTALL_SCOPE_REQUIRED = 214
    INSUFFICIENT_SCOPE = 215
    NO_DEFAULT_SCOPE = 216
    NO_POLICY = 217
    REVOKED_TOKEN = 218
    OVERRIDE_SCOPE_REQUIRED = 219
    INACTIVE_TOKEN = 220
    UNKNOWN_AUDIENCE = 221
    UNKNOWN_CLIENT = 222
    UNKNOWN_SCOPE = 223
    VIEW_SCOPE_REQUIRED = 224
    INCORRECT_AUDIENCE = 225
    INCORRECT_CLIENT_ORIGIN = 226
    INVALID_ARRAY_SIZE = 227
    INCORRECT_ISSUER = 228
    INVALID_TOKEN = 229

    @classmethod
    def from_raw(cls, value: int) -> ErrorCode:
        """The member for ``value``; a pseudo-member when it has no name."""
        ...
    def to_raw(self) -> int:
        """The raw integer value."""
        ...


class RejectReason(enum.IntEnum):
    """BACnet reject reason enumeration (Clause 18.9).

    An ``enum.IntEnum`` (#1816): members are ints, compare equal to their
    numbers and hash like them, so an int works wherever a member does. A
    value without a name (a proprietary or unknown one) is a pseudo-member:
    ``RejectReason(200)`` and ``RejectReason.from_raw(200)`` both give one, equal to
    200, with ``name`` None and repr ``RejectReason(200)``. A number outside
    0 to 255 raises ValueError.
    """

    OTHER = 0
    BUFFER_OVERFLOW = 1
    INCONSISTENT_PARAMETERS = 2
    INVALID_PARAMETER_DATA_TYPE = 3
    INVALID_TAG = 4
    MISSING_REQUIRED_PARAMETER = 5
    PARAMETER_OUT_OF_RANGE = 6
    TOO_MANY_ARGUMENTS = 7
    UNDEFINED_ENUMERATION = 8
    UNRECOGNIZED_SERVICE = 9
    INVALID_DATA_ENCODING = 10

    @classmethod
    def from_raw(cls, value: int) -> RejectReason:
        """The member for ``value``; a pseudo-member when it has no name."""
        ...
    def to_raw(self) -> int:
        """The raw integer value."""
        ...


class AbortReason(enum.IntEnum):
    """BACnet abort reason enumeration (Clause 18.10).

    An ``enum.IntEnum`` (#1816): members are ints, compare equal to their
    numbers and hash like them, so an int works wherever a member does. A
    value without a name (a proprietary or unknown one) is a pseudo-member:
    ``AbortReason(200)`` and ``AbortReason.from_raw(200)`` both give one, equal to
    200, with ``name`` None and repr ``AbortReason(200)``. A number outside
    0 to 255 raises ValueError.
    """

    OTHER = 0
    BUFFER_OVERFLOW = 1
    INVALID_APDU_IN_THIS_STATE = 2
    PREEMPTED_BY_HIGHER_PRIORITY_TASK = 3
    SEGMENTATION_NOT_SUPPORTED = 4
    SECURITY_ERROR = 5
    INSUFFICIENT_SECURITY = 6
    WINDOW_SIZE_OUT_OF_RANGE = 7
    APPLICATION_EXCEEDED_REPLY_TIME = 8
    OUT_OF_RESOURCES = 9
    TSM_TIMEOUT = 10
    APDU_TOO_LONG = 11
    INCONSISTENT_ATTRIBUTES = 12

    @classmethod
    def from_raw(cls, value: int) -> AbortReason:
        """The member for ``value``; a pseudo-member when it has no name."""
        ...
    def to_raw(self) -> int:
        """The raw integer value."""
        ...


class Polarity(enum.IntEnum):
    """BACnet polarity of a Binary Input or Output (Clause 12, BACnetPolarity).

    An ``enum.IntEnum`` (#2580): members are ints, compare equal to their
    numbers and hash like them, so an int works wherever a member does, as in
    ``add_binary_input(polarity=...)``, ``add_binary_output(polarity=...)``
    and ``set_polarity_local``. A value without a name is a pseudo-member:
    ``Polarity(7)`` and ``Polarity.from_raw(7)`` both give one, equal to 7,
    with ``name`` None and repr ``Polarity(7)``, which those calls refuse
    with VALUE_OUT_OF_RANGE. A number outside 0 to 4294967295 raises
    ValueError.
    """

    NORMAL = 0
    REVERSE = 1

    @classmethod
    def from_raw(cls, value: int) -> Polarity:
        """The member for ``value``; a pseudo-member when it has no name."""
        ...
    def to_raw(self) -> int:
        """The raw integer value."""
        ...


class EngineeringUnits(enum.IntEnum):
    """BACnet engineering units (Clause 21, BACnetEngineeringUnits).

    An ``enum.IntEnum`` (#1816): members are ints, compare equal to their
    numbers and hash like them, so an int works wherever a member does. A
    value without a name (a proprietary or unknown one) is a pseudo-member:
    ``EngineeringUnits(1000)`` and ``EngineeringUnits.from_raw(1000)`` both give one, equal to
    1000, with ``name`` None and repr ``EngineeringUnits(1000)``. A number outside
    0 to 4294967295 raises ValueError.
    """

    METERS_PER_SECOND_PER_SECOND = 166
    SQUARE_METERS = 0
    SQUARE_CENTIMETERS = 116
    SQUARE_FEET = 1
    SQUARE_INCHES = 115
    CURRENCY1 = 105
    CURRENCY2 = 106
    CURRENCY3 = 107
    CURRENCY4 = 108
    CURRENCY5 = 109
    CURRENCY6 = 110
    CURRENCY7 = 111
    CURRENCY8 = 112
    CURRENCY9 = 113
    CURRENCY10 = 114
    MILLIAMPERES = 2
    AMPERES = 3
    AMPERES_PER_METER = 167
    AMPERES_PER_SQUARE_METER = 168
    AMPERE_SQUARE_METERS = 169
    DECIBELS = 199
    DECIBELS_MILLIVOLT = 200
    DECIBELS_VOLT = 201
    FARADS = 170
    HENRYS = 171
    OHMS = 4
    OHM_METER_SQUARED_PER_METER = 237
    OHM_METERS = 172
    MILLIOHMS = 145
    KILOOHMS = 122
    MEGAOHMS = 123
    MICROSIEMENS = 190
    MILLISIEMENS = 202
    SIEMENS = 173
    SIEMENS_PER_METER = 174
    TESLAS = 175
    VOLTS = 5
    MILLIVOLTS = 124
    KILOVOLTS = 6
    MEGAVOLTS = 7
    VOLT_AMPERES = 8
    KILOVOLT_AMPERES = 9
    MEGAVOLT_AMPERES = 10
    VOLT_AMPERES_REACTIVE = 11
    KILOVOLT_AMPERES_REACTIVE = 12
    MEGAVOLT_AMPERES_REACTIVE = 13
    VOLTS_PER_KELVIN = 176
    VOLTS_PER_METER = 177
    DEGREES_PHASE = 14
    POWER_FACTOR = 15
    WEBERS = 178
    AMPERE_SECONDS = 238
    VOLT_AMPERE_HOURS = 239
    KILOVOLT_AMPERE_HOURS = 240
    MEGAVOLT_AMPERE_HOURS = 241
    VOLT_AMPERE_REACTIVE_HOURS = 242
    KILOVOLT_AMPERE_REACTIVE_HOURS = 243
    MEGAVOLT_AMPERE_REACTIVE_HOURS = 244
    VOLT_SQUARE_HOURS = 245
    AMPERE_SQUARE_HOURS = 246
    JOULES = 16
    KILOJOULES = 17
    KILOJOULES_PER_KILOGRAM = 125
    MEGAJOULES = 126
    WATT_HOURS = 18
    KILOWATT_HOURS = 19
    MEGAWATT_HOURS = 146
    WATT_REACTIVE_HOURS = 203
    KILOWATT_REACTIVE_HOURS = 204
    MEGAWATT_REACTIVE_HOURS = 205
    BTUS = 20
    KILO_BTUS = 147
    MEGA_BTUS = 148
    THERMS = 21
    TON_HOURS = 22
    JOULES_PER_KILOGRAM_DRY_AIR = 23
    KILOJOULES_PER_KILOGRAM_DRY_AIR = 149
    MEGAJOULES_PER_KILOGRAM_DRY_AIR = 150
    BTUS_PER_POUND_DRY_AIR = 24
    BTUS_PER_POUND = 117
    JOULES_PER_KELVIN = 127
    KILOJOULES_PER_KELVIN = 151
    MEGAJOULES_PER_KELVIN = 152
    JOULES_PER_KILOGRAM_KELVIN = 128
    NEWTON = 153
    CYCLES_PER_HOUR = 25
    CYCLES_PER_MINUTE = 26
    HERTZ = 27
    KILOHERTZ = 129
    MEGAHERTZ = 130
    PER_HOUR = 131
    GRAMS_OF_WATER_PER_KILOGRAM_DRY_AIR = 28
    PERCENT_RELATIVE_HUMIDITY = 29
    MICROMETERS = 194
    MILLIMETERS = 30
    CENTIMETERS = 118
    KILOMETERS = 193
    METERS = 31
    INCHES = 32
    FEET = 33
    CANDELAS = 179
    CANDELAS_PER_SQUARE_METER = 180
    WATTS_PER_SQUARE_FOOT = 34
    WATTS_PER_SQUARE_METER = 35
    LUMENS = 36
    LUXES = 37
    FOOT_CANDLES = 38
    MILLIGRAMS = 196
    GRAMS = 195
    KILOGRAMS = 39
    POUNDS_MASS = 40
    TONS = 41
    GRAMS_PER_SECOND = 154
    GRAMS_PER_MINUTE = 155
    KILOGRAMS_PER_SECOND = 42
    KILOGRAMS_PER_MINUTE = 43
    KILOGRAMS_PER_HOUR = 44
    POUNDS_MASS_PER_SECOND = 119
    POUNDS_MASS_PER_MINUTE = 45
    POUNDS_MASS_PER_HOUR = 46
    TONS_PER_HOUR = 156
    MILLIWATTS = 132
    WATTS = 47
    KILOWATTS = 48
    MEGAWATTS = 49
    BTUS_PER_HOUR = 50
    KILO_BTUS_PER_HOUR = 157
    JOULES_PER_HOUR = 247
    HORSEPOWER = 51
    TONS_REFRIGERATION = 52
    PASCALS = 53
    HECTOPASCALS = 133
    KILOPASCALS = 54
    MILLIBARS = 134
    BARS = 55
    POUNDS_FORCE_PER_SQUARE_INCH = 56
    MILLIMETERS_OF_WATER = 206
    CENTIMETERS_OF_WATER = 57
    INCHES_OF_WATER = 58
    MILLIMETERS_OF_MERCURY = 59
    CENTIMETERS_OF_MERCURY = 60
    INCHES_OF_MERCURY = 61
    DEGREES_CELSIUS = 62
    KELVIN = 63
    KELVIN_PER_HOUR = 181
    KELVIN_PER_MINUTE = 182
    DEGREES_FAHRENHEIT = 64
    DEGREE_DAYS_CELSIUS = 65
    DEGREE_DAYS_FAHRENHEIT = 66
    DELTA_DEGREES_FAHRENHEIT = 120
    DELTA_KELVIN = 121
    YEARS = 67
    MONTHS = 68
    WEEKS = 69
    DAYS = 70
    HOURS = 71
    MINUTES = 72
    SECONDS = 73
    HUNDREDTHS_SECONDS = 158
    MILLISECONDS = 159
    NEWTON_METERS = 160
    MILLIMETERS_PER_SECOND = 161
    MILLIMETERS_PER_MINUTE = 162
    METERS_PER_SECOND = 74
    METERS_PER_MINUTE = 163
    METERS_PER_HOUR = 164
    KILOMETERS_PER_HOUR = 75
    FEET_PER_SECOND = 76
    FEET_PER_MINUTE = 77
    MILES_PER_HOUR = 78
    CUBIC_FEET = 79
    CUBIC_METERS = 80
    IMPERIAL_GALLONS = 81
    MILLILITERS = 197
    LITERS = 82
    US_GALLONS = 83
    CUBIC_FEET_PER_SECOND = 142
    CUBIC_FEET_PER_MINUTE = 84
    MILLION_STANDARD_CUBIC_FEET_PER_MINUTE = 254
    CUBIC_FEET_PER_HOUR = 191
    CUBIC_FEET_PER_DAY = 248
    STANDARD_CUBIC_FEET_PER_DAY = 47808
    MILLION_STANDARD_CUBIC_FEET_PER_DAY = 47809
    THOUSAND_CUBIC_FEET_PER_DAY = 47810
    THOUSAND_STANDARD_CUBIC_FEET_PER_DAY = 47811
    POUNDS_MASS_PER_DAY = 47812
    CUBIC_METERS_PER_SECOND = 85
    CUBIC_METERS_PER_MINUTE = 165
    CUBIC_METERS_PER_HOUR = 135
    CUBIC_METERS_PER_DAY = 249
    IMPERIAL_GALLONS_PER_MINUTE = 86
    MILLILITERS_PER_SECOND = 198
    LITERS_PER_SECOND = 87
    LITERS_PER_MINUTE = 88
    LITERS_PER_HOUR = 136
    US_GALLONS_PER_MINUTE = 89
    US_GALLONS_PER_HOUR = 192
    DEGREES_ANGULAR = 90
    DEGREES_CELSIUS_PER_HOUR = 91
    DEGREES_CELSIUS_PER_MINUTE = 92
    DEGREES_FAHRENHEIT_PER_HOUR = 93
    DEGREES_FAHRENHEIT_PER_MINUTE = 94
    JOULE_SECONDS = 183
    KILOGRAMS_PER_CUBIC_METER = 186
    KILOWATT_HOURS_PER_SQUARE_METER = 137
    KILOWATT_HOURS_PER_SQUARE_FOOT = 138
    WATT_HOURS_PER_CUBIC_METER = 250
    JOULES_PER_CUBIC_METER = 251
    MEGAJOULES_PER_SQUARE_METER = 139
    MEGAJOULES_PER_SQUARE_FOOT = 140
    MOLE_PERCENT = 252
    NO_UNITS = 95
    NEWTON_SECONDS = 187
    NEWTONS_PER_METER = 188
    PARTS_PER_MILLION = 96
    PARTS_PER_BILLION = 97
    PASCAL_SECONDS = 253
    PERCENT = 98
    PERCENT_OBSCURATION_PER_FOOT = 143
    PERCENT_OBSCURATION_PER_METER = 144
    PERCENT_PER_SECOND = 99
    PER_MINUTE = 100
    PER_SECOND = 101
    PSI_PER_DEGREE_FAHRENHEIT = 102
    RADIANS = 103
    RADIANS_PER_SECOND = 184
    REVOLUTIONS_PER_MINUTE = 104
    SQUARE_METERS_PER_NEWTON = 185
    WATTS_PER_METER_PER_KELVIN = 189
    WATTS_PER_SQUARE_METER_KELVIN = 141
    PER_MILLE = 207
    GRAMS_PER_GRAM = 208
    KILOGRAMS_PER_KILOGRAM = 209
    GRAMS_PER_KILOGRAM = 210
    MILLIGRAMS_PER_GRAM = 211
    MILLIGRAMS_PER_KILOGRAM = 212
    GRAMS_PER_MILLILITER = 213
    GRAMS_PER_LITER = 214
    MILLIGRAMS_PER_LITER = 215
    MICROGRAMS_PER_LITER = 216
    GRAMS_PER_CUBIC_METER = 217
    MILLIGRAMS_PER_CUBIC_METER = 218
    MICROGRAMS_PER_CUBIC_METER = 219
    NANOGRAMS_PER_CUBIC_METER = 220
    GRAMS_PER_CUBIC_CENTIMETER = 221
    BECQUERELS = 222
    KILOBECQUERELS = 223
    MEGABECQUERELS = 224
    GRAY = 225
    MILLIGRAY = 226
    MICROGRAY = 227
    SIEVERTS = 228
    MILLISIEVERTS = 229
    MICROSIEVERTS = 230
    MICROSIEVERTS_PER_HOUR = 231
    MILLIREMS = 47814
    MILLIREMS_PER_HOUR = 47815
    DECIBELS_A = 232
    NEPHELOMETRIC_TURBIDITY_UNIT = 233
    PH = 234
    GRAMS_PER_SQUARE_METER = 235
    MINUTES_PER_KELVIN = 236
    DEGREES_LOVIBOND = 47816
    ALCOHOL_BY_VOLUME = 47817
    INTERNATIONAL_BITTERING_UNITS = 47818
    EUROPEAN_BITTERNESS_UNITS = 47819
    DEGREES_PLATO = 47820
    SPECIFIC_GRAVITY = 47821
    EUROPEAN_BREWING_CONVENTION = 47822
    PER_DAY = 47823
    PER_MILLISECOND = 47824
    YARDS = 47825
    MILES = 47826
    NAUTICAL_MILES = 47827
    NANOGRAMS = 47828
    MICROGRAMS = 47829
    METRIC_TONNES = 47830
    SHORT_TONS = 47831
    LONG_TONS = 47832
    GRAMS_PER_HOUR = 47833
    GRAMS_PER_DAY = 47834
    KILOGRAMS_PER_DAY = 47835
    SHORT_TONS_PER_SECOND = 47836
    SHORT_TONS_PER_MINUTE = 47837
    SHORT_TONS_PER_HOUR = 47838
    SHORT_TONS_PER_DAY = 47839
    METRIC_TONNES_PER_SECOND = 47840
    METRIC_TONNES_PER_MINUTE = 47841
    METRIC_TONNES_PER_HOUR = 47842
    METRIC_TONNES_PER_DAY = 47843
    LONG_TONS_PER_SECOND = 47844
    LONG_TONS_PER_MINUTE = 47845
    LONG_TONS_PER_HOUR = 47846
    LONG_TONS_PER_DAY = 47847
    BTUS_PER_SECOND = 47848
    BTUS_PER_MINUTE = 47849
    BTUS_PER_DAY = 47850
    KILO_BTUS_PER_SECOND = 47851
    KILO_BTUS_PER_MINUTE = 47852
    KILO_BTUS_PER_DAY = 47853
    MEGA_BTUS_PER_SECOND = 47854
    MEGA_BTUS_PER_MINUTE = 47855
    MEGA_BTUS_PER_HOUR = 47856
    MEGA_BTUS_PER_DAY = 47857
    JOULES_PER_SECOND = 47858
    JOULES_PER_MINUTE = 47859
    JOULES_PER_DAY = 47860
    KILOJOULES_PER_SECOND = 47861
    KILOJOULES_PER_MINUTE = 47862
    KILOJOULES_PER_HOUR = 47863
    KILOJOULES_PER_DAY = 47864
    MEGAJOULES_PER_SECOND = 47865
    MEGAJOULES_PER_MINUTE = 47866
    MEGAJOULES_PER_HOUR = 47867
    MEGAJOULES_PER_DAY = 47868
    DEGREES_CELSIUS_PER_DAY = 47869
    KELVIN_PER_DAY = 47870
    DEGREES_FAHRENHEIT_PER_DAY = 47871
    DELTA_DEGREES_CELSIUS = 47872
    MILLION_CUBIC_FEET_PER_MINUTE = 47873
    MILLION_CUBIC_FEET_PER_DAY = 47874
    IMPERIAL_GALLONS_PER_SECOND = 47875
    IMPERIAL_GALLONS_PER_HOUR = 47876
    IMPERIAL_GALLONS_PER_DAY = 47877
    LITERS_PER_DAY = 47878
    US_GALLONS_PER_SECOND = 47879
    US_GALLONS_PER_DAY = 47880
    PERCENT_PER_MINUTE = 47881
    PERCENT_PER_HOUR = 47882
    PERCENT_PER_DAY = 47883
    PER_MILLION = 47884
    PER_BILLION = 47885
    MICROGRAMS_PER_GRAM = 47886
    NANOGRAMS_PER_GRAM = 47887
    MICROGRAMS_PER_KILOGRAM = 47888
    NANOGRAMS_PER_KILOGRAM = 47889
    MILLIGRAMS_PER_MILLILITER = 47890
    MICROGRAMS_PER_MILLILITER = 47891
    NANOGRAMS_PER_MILLILITER = 47892
    KILOGRAMS_PER_LITER = 47893
    NANOGRAMS_PER_LITER = 47894
    MILLIGRAMS_PER_CUBIC_CENTIMETER = 47895
    MICROGRAMS_PER_CUBIC_CENTIMETER = 47896
    NANOGRAMS_PER_CUBIC_CENTIMETER = 47897
    BTU_PER_HOUR_PER_WATT = 47898
    BTU_PER_WATT_HOUR_SEASONAL = 47899
    COEFFICIENT_OF_PERFORMANCE = 47900
    COEFFICIENT_OF_PERFORMANCE_SEASONAL = 47901
    KILOWATT_PER_TON_REFRIGERATION = 47902
    LUMENS_PER_WATT = 47903
    POUND_FORCE_FEET = 47904
    POUND_FORCE_INCHES = 47905
    OUNCE_FORCE_INCHES = 47906
    POUNDS_FORCE_PER_SQUARE_INCH_ABSOLUTE = 47907
    POUNDS_FORCE_PER_SQUARE_INCH_GAUGE = 47908
    MICROSIEMENS_PER_CENTIMETER = 47909
    MILLISIEMENS_PER_CENTIMETER = 47910
    MILLISIEMENS_PER_METER = 47911
    MILLIONS_OF_US_GALLONS = 47912
    MILLIONS_OF_IMPERIAL_GALLONS = 47913
    MILLILITERS_PER_MINUTE = 47914
    MILS_PER_YEAR = 47915
    MILLIMETERS_PER_YEAR = 47916
    PULSES_PER_MINUTE = 47917
    ACTIVE_ENERGY_PULSE_VALUE = 47918
    REACTIVE_ENERGY_PULSE_VALUE = 47919
    APPARENT_ENERGY_PULSE_VALUE = 47920
    VOLT_SQUARED_HOUR_PULSE_VALUE = 47921
    AMPERE_SQUARED_HOUR_PULSE_VALUE = 47922
    CUBIC_METER_PULSE_VALUE = 47923
    GIGAWATTS = 47924
    GIGAJOULES = 47925
    TERAJOULES = 47926
    GIGAWATT_HOURS = 47927
    GIGAWATT_REACTIVE_HOURS = 47928
    BITS_PER_SECOND = 47929
    KILOBITS_PER_SECOND = 47930
    MEGABITS_PER_SECOND = 47931
    GIGABITS_PER_SECOND = 47932
    BYTES_PER_SECOND = 47933
    KILOBYTES_PER_SECOND = 47934
    MEGABYTES_PER_SECOND = 47935
    GIGABYTES_PER_SECOND = 47936
    VOLUME1 = 47937
    VOLUME2 = 47938
    VOLUME3 = 47939
    VOLUME4 = 47940
    VOLUME5 = 47941
    VOLUME6 = 47942
    VOLUME7 = 47943
    VOLUME8 = 47944
    VOLUME9 = 47945
    VOLUME10 = 47946
    VOLUMETRIC_FLOW1 = 47947
    VOLUMETRIC_FLOW2 = 47948
    VOLUMETRIC_FLOW3 = 47949
    VOLUMETRIC_FLOW4 = 47950
    VOLUMETRIC_FLOW5 = 47951
    VOLUMETRIC_FLOW6 = 47952
    VOLUMETRIC_FLOW7 = 47953
    VOLUMETRIC_FLOW8 = 47954
    VOLUMETRIC_FLOW9 = 47955
    VOLUMETRIC_FLOW10 = 47956
    SITE_UNIT1 = 47958
    SITE_UNIT2 = 47959
    SITE_UNIT3 = 47960
    SITE_UNIT4 = 47961
    SITE_UNIT5 = 47962
    SITE_UNIT6 = 47963
    SITE_UNIT7 = 47964
    SITE_UNIT8 = 47965
    SITE_UNIT9 = 47966
    SITE_UNIT10 = 47967
    PARTICLES_PER_CUBIC_FOOT = 47968
    PARTICLES_PER_CUBIC_METER = 47969
    PICOCURIES_PER_LITER = 47970
    BECQUERELS_PER_CUBIC_METER = 47971
    GRAINS_OF_WATER_PER_POUND_DRY_AIR = 47972
    DEGREE_HOURS_CELSIUS = 47973
    DEGREE_HOURS_FAHRENHEIT = 47974
    DEGREE_MINUTES_CELSIUS = 47975
    DEGREE_MINUTES_FAHRENHEIT = 47976
    DEGREE_SECONDS_CELSIUS = 47977
    DEGREE_SECONDS_FAHRENHEIT = 47978
    MICROSECONDS = 47979
    NANOSECONDS = 47980
    PICOSECONDS = 47981

    @classmethod
    def from_raw(cls, value: int) -> EngineeringUnits:
        """The member for ``value``; a pseudo-member when it has no name."""
        ...
    def to_raw(self) -> int:
        """The raw integer value."""
        ...


@final
class AuditOperation:
    """BACnet audit operation.

    Typed Audit request mappings accept standard values 0..15 and proprietary
    values 32..63. ``from_raw()`` remains a lossless enum-wrapper constructor;
    reserved or wider values are rejected when used in a request mapping.
    """

    READ: AuditOperation
    WRITE: AuditOperation
    CREATE: AuditOperation
    DELETE: AuditOperation
    LIFE_SAFETY: AuditOperation
    ACKNOWLEDGE_ALARM: AuditOperation
    DEVICE_DISABLE_COMM: AuditOperation
    DEVICE_ENABLE_COMM: AuditOperation
    DEVICE_RESET: AuditOperation
    DEVICE_BACKUP: AuditOperation
    DEVICE_RESTORE: AuditOperation
    SUBSCRIPTION: AuditOperation
    NOTIFICATION: AuditOperation
    AUDITING_FAILURE: AuditOperation
    NETWORK_CHANGES: AuditOperation
    GENERAL: AuditOperation

    @staticmethod
    def from_raw(value: int) -> AuditOperation: ...
    def to_raw(self) -> int: ...
    @property
    def name(self) -> str | None:
        """The constant's name (``"READ"``), or None for a value without one."""
        ...
    def __repr__(self) -> str: ...
    def __eq__(self, other: object, /) -> bool: ...
    def __hash__(self) -> int: ...
    def __reduce__(self) -> tuple[Any, tuple[int]]:
        """Rebuild with ``from_raw(to_raw())``, for ``copy`` and ``pickle``."""
        ...


@final
class EnableDisable:
    """BACnet DeviceCommunicationControl enable/disable options (Clause 16.1)."""

    ENABLE: EnableDisable
    DISABLE: EnableDisable
    DISABLE_INITIATION: EnableDisable

    @staticmethod
    def from_raw(value: int) -> EnableDisable: ...
    def to_raw(self) -> int: ...
    @property
    def name(self) -> str | None:
        """The constant's name (``"ENABLE"``), or None for a value without one."""
        ...
    def __repr__(self) -> str: ...
    def __eq__(self, other: object, /) -> bool: ...
    def __hash__(self) -> int: ...
    def __reduce__(self) -> tuple[Any, tuple[int]]:
        """Rebuild with ``from_raw(to_raw())``, for ``copy`` and ``pickle``."""
        ...


@final
class ReinitializedState:
    """BACnet ReinitializeDevice state options (Clause 16.4)."""

    COLDSTART: ReinitializedState
    WARMSTART: ReinitializedState
    START_BACKUP: ReinitializedState
    END_BACKUP: ReinitializedState
    START_RESTORE: ReinitializedState
    END_RESTORE: ReinitializedState
    ABORT_RESTORE: ReinitializedState
    ACTIVATE_CHANGES: ReinitializedState

    @staticmethod
    def from_raw(value: int) -> ReinitializedState: ...
    def to_raw(self) -> int: ...
    @property
    def name(self) -> str | None:
        """The constant's name (``"COLDSTART"``), or None for a value without one."""
        ...
    def __repr__(self) -> str: ...
    def __eq__(self, other: object, /) -> bool: ...
    def __hash__(self) -> int: ...
    def __reduce__(self) -> tuple[Any, tuple[int]]:
        """Rebuild with ``from_raw(to_raw())``, for ``copy`` and ``pickle``."""
        ...


@final
class Segmentation:
    """BACnet segmentation support options (Clause 20.1.2.4)."""

    SEGMENTED_BOTH: Segmentation
    SEGMENTED_TRANSMIT: Segmentation
    SEGMENTED_RECEIVE: Segmentation
    NO_SEGMENTATION: Segmentation

    @staticmethod
    def from_raw(value: int) -> Segmentation: ...
    def to_raw(self) -> int: ...
    @property
    def name(self) -> str | None:
        """The constant's name (``"SEGMENTED_BOTH"``), or None for a value without one."""
        ...
    def __repr__(self) -> str: ...
    def __eq__(self, other: object, /) -> bool: ...
    def __hash__(self) -> int: ...
    def __reduce__(self) -> tuple[Any, tuple[int]]:
        """Rebuild with ``from_raw(to_raw())``, for ``copy`` and ``pickle``."""
        ...


@final
class EventState:
    """BACnet event state enumeration (Clause 12)."""

    NORMAL: EventState
    FAULT: EventState
    OFFNORMAL: EventState
    HIGH_LIMIT: EventState
    LOW_LIMIT: EventState
    LIFE_SAFETY_ALARM: EventState

    @staticmethod
    def from_raw(value: int) -> EventState: ...
    def to_raw(self) -> int: ...
    @property
    def name(self) -> str | None:
        """The constant's name (``"NORMAL"``), or None for a value without one."""
        ...
    def __repr__(self) -> str: ...
    def __eq__(self, other: object, /) -> bool: ...
    def __hash__(self) -> int: ...
    def __reduce__(self) -> tuple[Any, tuple[int]]:
        """Rebuild with ``from_raw(to_raw())``, for ``copy`` and ``pickle``."""
        ...


@final
class AcknowledgmentFilter:
    """GetEnrollmentSummary acknowledgment filter (Clause 13.11.1.1)."""

    ALL: AcknowledgmentFilter
    ACKED: AcknowledgmentFilter
    NOT_ACKED: AcknowledgmentFilter

    @staticmethod
    def from_raw(value: int) -> AcknowledgmentFilter: ...
    def to_raw(self) -> int: ...
    @property
    def name(self) -> str | None:
        """The constant's name (``"ALL"``), or None for a value without one."""
        ...
    def __repr__(self) -> str: ...
    def __eq__(self, other: object, /) -> bool: ...
    def __hash__(self) -> int: ...
    def __reduce__(self) -> tuple[Any, tuple[int]]:
        """Rebuild with ``from_raw(to_raw())``, for ``copy`` and ``pickle``."""
        ...


@final
class EnrollmentSummaryEventStateFilter:
    """GetEnrollmentSummary event-state filter (Clause 13.11.1.1)."""

    OFFNORMAL: EnrollmentSummaryEventStateFilter
    FAULT: EnrollmentSummaryEventStateFilter
    NORMAL: EnrollmentSummaryEventStateFilter
    ALL: EnrollmentSummaryEventStateFilter
    ACTIVE: EnrollmentSummaryEventStateFilter

    @staticmethod
    def from_raw(value: int) -> EnrollmentSummaryEventStateFilter: ...
    def to_raw(self) -> int: ...
    @property
    def name(self) -> str | None:
        """The constant's name (``"OFFNORMAL"``), or None for a value without one."""
        ...
    def __repr__(self) -> str: ...
    def __eq__(self, other: object, /) -> bool: ...
    def __hash__(self) -> int: ...
    def __reduce__(self) -> tuple[Any, tuple[int]]:
        """Rebuild with ``from_raw(to_raw())``, for ``copy`` and ``pickle``."""
        ...


@final
class EventType:
    """BACnet event type enumeration (Clause 12.12.6)."""

    CHANGE_OF_BITSTRING: EventType
    CHANGE_OF_STATE: EventType
    CHANGE_OF_VALUE: EventType
    COMMAND_FAILURE: EventType
    FLOATING_LIMIT: EventType
    OUT_OF_RANGE: EventType
    CHANGE_OF_LIFE_SAFETY: EventType
    EXTENDED: EventType
    BUFFER_READY: EventType
    UNSIGNED_RANGE: EventType
    ACCESS_EVENT: EventType
    DOUBLE_OUT_OF_RANGE: EventType
    SIGNED_OUT_OF_RANGE: EventType
    UNSIGNED_OUT_OF_RANGE: EventType
    CHANGE_OF_CHARACTERSTRING: EventType
    CHANGE_OF_STATUS_FLAGS: EventType
    CHANGE_OF_RELIABILITY: EventType
    NONE: EventType
    CHANGE_OF_DISCRETE_VALUE: EventType
    CHANGE_OF_TIMER: EventType

    @staticmethod
    def from_raw(value: int) -> EventType: ...
    def to_raw(self) -> int: ...
    @property
    def name(self) -> str | None:
        """The constant's name (``"CHANGE_OF_BITSTRING"``), or None for a value without one."""
        ...
    def __repr__(self) -> str: ...
    def __eq__(self, other: object, /) -> bool: ...
    def __hash__(self) -> int: ...
    def __reduce__(self) -> tuple[Any, tuple[int]]:
        """Rebuild with ``from_raw(to_raw())``, for ``copy`` and ``pickle``."""
        ...


@final
class NotifyType:
    """BACnetNotifyType (Clause 21): whether a transition is reported as an alarm or an event."""

    ALARM: NotifyType
    EVENT: NotifyType
    ACK_NOTIFICATION: NotifyType

    @staticmethod
    def from_raw(value: int) -> NotifyType: ...
    def to_raw(self) -> int: ...
    @property
    def name(self) -> str | None:
        """The constant's name (``"ALARM"``), or None for a value without one."""
        ...
    def __repr__(self) -> str: ...
    def __eq__(self, other: object, /) -> bool: ...
    def __hash__(self) -> int: ...
    def __reduce__(self) -> tuple[Any, tuple[int]]:
        """Rebuild with ``from_raw(to_raw())``, for ``copy`` and ``pickle``."""
        ...


@final
class MessagePriority:
    """BACnet text message priority (Clause 16.5)."""

    NORMAL: MessagePriority
    URGENT: MessagePriority

    @staticmethod
    def from_raw(value: int) -> MessagePriority: ...
    def to_raw(self) -> int: ...
    @property
    def name(self) -> str | None:
        """The constant's name (``"NORMAL"``), or None for a value without one."""
        ...
    def __repr__(self) -> str: ...
    def __eq__(self, other: object, /) -> bool: ...
    def __hash__(self) -> int: ...
    def __reduce__(self) -> tuple[Any, tuple[int]]:
        """Rebuild with ``from_raw(to_raw())``, for ``copy`` and ``pickle``."""
        ...


@final
class VTClass:
    """BACnet virtual terminal class for VT-Open (Clause 17.2)."""

    DEFAULT_TERMINAL: VTClass
    ANSI_X3_64: VTClass
    DEC_VT52: VTClass
    DEC_VT100: VTClass
    DEC_VT220: VTClass
    HP_700_94: VTClass
    IBM_3130: VTClass

    @staticmethod
    def from_raw(value: int) -> VTClass: ...
    def to_raw(self) -> int: ...
    @property
    def name(self) -> str | None:
        """The constant's name (``"DEFAULT_TERMINAL"``), or None for a value without one."""
        ...
    def __repr__(self) -> str: ...
    def __eq__(self, other: object, /) -> bool: ...
    def __hash__(self) -> int: ...
    def __reduce__(self) -> tuple[Any, tuple[int]]:
        """Rebuild with ``from_raw(to_raw())``, for ``copy`` and ``pickle``."""
        ...


@final
class LifeSafetyOperation:
    """BACnet life safety operation codes (Clause 12.15.13, Table 12-54)."""

    NONE: LifeSafetyOperation
    SILENCE: LifeSafetyOperation
    SILENCE_AUDIBLE: LifeSafetyOperation
    SILENCE_VISUAL: LifeSafetyOperation
    RESET: LifeSafetyOperation
    RESET_ALARM: LifeSafetyOperation
    RESET_FAULT: LifeSafetyOperation
    UNSILENCE: LifeSafetyOperation
    UNSILENCE_AUDIBLE: LifeSafetyOperation
    UNSILENCE_VISUAL: LifeSafetyOperation

    @staticmethod
    def from_raw(value: int) -> LifeSafetyOperation: ...
    def to_raw(self) -> int: ...
    @property
    def name(self) -> str | None:
        """The constant's name (``"NONE"``), or None for a value without one."""
        ...
    def __repr__(self) -> str: ...
    def __eq__(self, other: object, /) -> bool: ...
    def __hash__(self) -> int: ...
    def __reduce__(self) -> tuple[Any, tuple[int]]:
        """Rebuild with ``from_raw(to_raw())``, for ``copy`` and ``pickle``."""
        ...


@final
class Reliability:
    """BACnet reliability (Clause 12), for ``BACnetServer.set_reliability_local``.

    Vendor values run from 64 to 65535; use ``Reliability.from_raw(n)`` for one.
    """

    NO_FAULT_DETECTED: Reliability
    NO_SENSOR: Reliability
    OVER_RANGE: Reliability
    UNDER_RANGE: Reliability
    OPEN_LOOP: Reliability
    SHORTED_LOOP: Reliability
    NO_OUTPUT: Reliability
    UNRELIABLE_OTHER: Reliability
    PROCESS_ERROR: Reliability
    MULTI_STATE_FAULT: Reliability
    CONFIGURATION_ERROR: Reliability
    COMMUNICATION_FAILURE: Reliability
    MEMBER_FAULT: Reliability
    MONITORED_OBJECT_FAULT: Reliability
    TRIPPED: Reliability
    LAMP_FAILURE: Reliability
    ACTIVATION_FAILURE: Reliability
    RENEW_DHCP_FAILURE: Reliability
    RENEW_FD_REGISTRATION_FAILURE: Reliability
    RESTART_AUTO_NEGOTIATION_FAILURE: Reliability
    RESTART_FAILURE: Reliability
    PROPRIETARY_COMMAND_FAILURE: Reliability
    FAULTS_LISTED: Reliability
    REFERENCED_OBJECT_FAULT: Reliability
    MULTI_STATE_OUT_OF_RANGE: Reliability

    @staticmethod
    def from_raw(value: int) -> Reliability: ...
    def to_raw(self) -> int: ...
    @property
    def name(self) -> str | None:
        """The constant's name (``"NO_SENSOR"``), or None for a value without one."""
        ...
    def __repr__(self) -> str: ...
    def __eq__(self, other: object, /) -> bool: ...
    def __hash__(self) -> int: ...
    def __reduce__(self) -> tuple[Any, tuple[int]]:
        """Rebuild with ``from_raw(to_raw())``, for ``copy`` and ``pickle``."""
        ...


# ---------------------------------------------------------------------------
# Core types
# ---------------------------------------------------------------------------

@final
class ObjectIdentifier:
    """BACnet Object Identifier (10-bit type + 22-bit instance number).

    For u32-representable values, types above 1023 or instances above 4,194,303
    raise ValueError. Integers outside u32 raise OverflowError.
    Valid proprietary types and the wire wildcard instance are accepted.

    ``copy.copy``, ``copy.deepcopy`` and ``pickle`` (every protocol) rebuild
    an equal identifier through this constructor.
    """

    def __new__(cls, object_type: ObjectType, instance: int) -> ObjectIdentifier: ...

    @property
    def object_type(self) -> ObjectType: ...

    @property
    def instance(self) -> int: ...

    def __repr__(self) -> str: ...
    def __eq__(self, other: object, /) -> bool: ...
    def __hash__(self) -> int: ...


@final
class BACnetTimeStamp:
    """Lossless BACnetTimeStamp CHOICE.

    Time components accept their normal BACnet ranges or 255 for unspecified.
    Date accepts full years 1900..2154 or 255 for unspecified, months 1..14,
    days 1..34, and days-of-week 1..7; each non-year date field also accepts
    255 for unspecified. Supplied values are never normalized.

    ``copy.copy``, ``copy.deepcopy`` and ``pickle`` (every protocol) rebuild
    an equal timestamp from its encoded CHOICE, so one read from a peer with
    a field outside those ranges copies too.
    """

    @staticmethod
    def sequence_number(value: int) -> BACnetTimeStamp:
        """Construct the Sequence Number CHOICE with a value in 0..65535;
        another integer raises OverflowError."""
        ...
    @staticmethod
    def time(
        hour: int, minute: int, second: int, hundredths: int
    ) -> BACnetTimeStamp:
        """Construct the Time CHOICE."""
        ...
    @staticmethod
    def date_time(
        date: tuple[int, int, int, int],
        time: tuple[int, int, int, int],
    ) -> BACnetTimeStamp:
        """Construct DateTime from ``(full_year, month, day, day_of_week)`` and Time tuples."""
        ...

    @property
    def kind(self) -> str:
        """Selected CHOICE: ``sequence_number``, ``time``, or ``date_time``."""
        ...

    @property
    def value(
        self,
    ) -> int | tuple[int, int, int, int] | tuple[
        tuple[int, int, int, int], tuple[int, int, int, int]
    ]:
        """Exact selected value, using a full year for the Date tuple (255
        when unspecified), as ``PropertyValue.date`` reads."""
        ...

    def __repr__(self) -> str: ...
    def __eq__(self, other: object, /) -> bool: ...


@type_check_only
class ActionCommand(TypedDict):
    """One write in a Command object's action list (``BACnetActionCommand``).

    Unknown keys raise ValueError and wrong types raise TypeError. A
    ``device_identifier`` naming another Device sends that write there as a
    confirmed WriteProperty when the server has a binding for the Device;
    with none, the command fails when the list runs. A ``device_identifier``
    that isn't a Device raises ValueError. A read of Action gives each
    command in this form, with every key present.
    """

    object_identifier: ObjectIdentifier
    property_identifier: PropertyIdentifier
    property_value: PropertyValue
    property_array_index: NotRequired[int | None]
    # 1..=16; other values raise BacnetProtocolError (VALUE_OUT_OF_RANGE), and
    # values outside 0..=255 OverflowError.
    priority: NotRequired[int | None]
    # Seconds to wait after this write, before the next one or the end.
    post_delay: NotRequired[int | None]
    # A failed write with this set stops the rest of the list. Default False.
    quit_on_failure: NotRequired[bool]
    device_identifier: NotRequired[ObjectIdentifier | None]
    # A read of Action carries the flag a run sets. add_command accepts it so a
    # read mapping can be given back, but ignores it: a command starts False.
    write_successful: NotRequired[bool]


@type_check_only
class DeviceObjectPropertyReference(TypedDict):
    """A property (``BACnetDeviceObjectPropertyReference``), in this device or
    the one ``device_identifier`` names: a Channel or Trend Log Multiple
    member, or the property whose value decides when an access rule applies,
    such as a Schedule's Present_Value. A member list also takes an
    ``(object, property)`` or ``(object, property, array_index)`` tuple for a
    property in this device, and stores a member naming the server's own
    Device in its local form.

    Typed reads include all four keys; absent optional device and array
    index fields are ``None``. Single reference reads from Trend Log,
    Averaging and Event Enrollment use this same mapping. Reserved instance
    4194303 remains an explicit ObjectIdentifier, including unset references.

    Unknown or missing keys and a ``device_identifier`` that isn't a Device
    raise ValueError, a ``property_array_index`` outside unsigned32
    OverflowError, and wrong types TypeError. The server reads only its own objects, so a Trend Log
    Multiple member naming another Device logs a failure instead of a value.
    A read of a Channel's, Schedule's or Trend Log Multiple's member list, or
    of a Global Group's Group_Members, gives each reference in this form,
    with every key present.
    """

    object_identifier: ObjectIdentifier
    property_identifier: PropertyIdentifier
    # 0..=4294967295; one element of an array property.
    property_array_index: NotRequired[int | None]
    device_identifier: NotRequired[ObjectIdentifier | None]


@type_check_only
class AccessRule(TypedDict):
    """One element of an Access Rights rule array (``BACnetAccessRule``).

    A missing or ``None`` ``time_range`` means the rule applies at any time
    (ALWAYS), and a missing or ``None`` ``location`` that it covers every
    access point (ALL). A ``location`` is an Access Point or Access Zone, as
    an ``ObjectIdentifier`` in this device or a ``(device, object)`` pair.
    A read of Positive_Access_Rules or Negative_Access_Rules gives each
    rule in this form, with every key present.
    """

    enable: bool
    time_range: NotRequired[DeviceObjectPropertyReference | None]
    location: NotRequired[
        ObjectIdentifier | tuple[ObjectIdentifier, ObjectIdentifier] | None
    ]


@type_check_only
class AssignedAccessRights(TypedDict):
    """One credential assignment; both keys are required.

    The reference names Access Rights locally or as a (Device, object) pair.
    Instance 4194303 retains the native unused-marker semantics.
    """

    assigned_access_rights: ObjectIdentifier | tuple[ObjectIdentifier, ObjectIdentifier]
    enable: bool


@type_check_only
class AccessRulePosition(TypedDict):
    """A rule's original one-based position within its positive or negative array."""

    access_rights: ObjectIdentifier
    kind: Literal["positive", "negative"]
    index: int


@type_check_only
class UnresolvedAccessRights(TypedDict):
    """An unresolved assignment, retaining its reference and original one-based index."""

    index: int
    reference: ObjectIdentifier | tuple[ObjectIdentifier, ObjectIdentifier]
    reason: Literal["remote", "wildcard_device", "not_access_rights", "missing", "unreadable"]


@type_check_only
class AccessRightsEvaluation(TypedDict):
    """Plain mapping of the native rights stage; every key is always present.

    A grant may coexist with unresolved assignments. It is not a final
    authorization result. Nullable rule and denial-event evidence use None.
    These TypedDicts describe values; no result classes are exported at runtime.
    """

    decision: Literal["granted", "denied", "exempt"]
    access_event: int | None
    rule: AccessRulePosition | None
    unresolved: list[UnresolvedAccessRights]


# One Access Point Authentication_Policy_List element
# (``BACnetAuthenticationPolicy``): the ``(credential_data_input, index)``
# entries, each Credential Data Input an ``ObjectIdentifier`` in this device
# or a ``(device, object)`` pair, then whether the order is enforced and the
# timeout in seconds (0 for none). A read of the list gives each element in
# this form.
AuthenticationPolicy = tuple[
    list[tuple[ObjectIdentifier | tuple[ObjectIdentifier, ObjectIdentifier], int]],
    bool,
    int,
]


@type_check_only
class NameValue(TypedDict):
    """One Tags element (``BACnetNameValue``): a tag name, which may not
    hold a semicolon, and a primitive value, or ``None`` (or no ``value``
    key) for a semantic tag. The ``tags`` keyword of the object builders
    takes a list of these, the form a typed Tags read gives."""

    name: str
    value: NotRequired[PropertyValue | None]


# A date ``(year, month, day, day_of_week)`` with the full year, and a time
# ``(hour, minute, second, hundredths)``; 255 marks an unspecified field.
BACnetDate = tuple[int, int, int, int]
BACnetTime = tuple[int, int, int, int]


@type_check_only
class ShedLevel(TypedDict):
    """A Load Control shed level (``BACnetShedLevel``), the form a typed
    read of Requested_Shed_Level gives: a ``percent`` or a ``level`` with an
    ``int`` value, or an ``amount`` of kilowatts with a ``float``."""

    kind: Literal["percent", "level", "amount"]
    value: int | float


# What a Load Control's ``shed`` callable answers (#2479): where the loads
# stand, then the expected and the actual level, in the requested choice.
ShedStatus = tuple[Literal["waiting", "shedding", "compliant"], ShedLevel, ShedLevel]
# One Weekly_Schedule or exception entry: the time and the value from then.
TimeValue = tuple[BACnetTime, PropertyValue]


@type_check_only
class CalendarDate(TypedDict):
    kind: Literal["date"]
    date: BACnetDate


@type_check_only
class CalendarDateRange(TypedDict):
    kind: Literal["date_range"]
    start_date: BACnetDate
    end_date: BACnetDate


@type_check_only
class CalendarWeekNDay(TypedDict):
    kind: Literal["week_n_day"]
    # Each 255 for any.
    month: int
    week_of_month: int
    day_of_week: int


# One Date_List entry, or an exception's own period (``BACnetCalendarEntry``).
CalendarEntry = CalendarDate | CalendarDateRange | CalendarWeekNDay


@type_check_only
class SpecialEvent(TypedDict):
    """One Exception_Schedule event (``BACnetSpecialEvent``): its period, a
    calendar entry or a Calendar's ``ObjectIdentifier``, its time-values and
    its priority, 1 (highest) to 16."""

    period: CalendarEntry | ObjectIdentifier
    time_values: list[TimeValue]
    priority: int


@type_check_only
class AuditReporterConfiguration(TypedDict):
    """Owned pre-start target Reporter settings; no Python callbacks."""
    instance: int
    audit_level: Literal["none", "audit_config", "audit_all"]
    auditable_operations: int
    issue_confirmed_notifications: bool
    monitored_objects: NotRequired[list[ObjectIdentifier | ObjectType | None] | None]
    audit_priority_filter: NotRequired[int | None]
    # Paired Maximum_Send_Delay/Send_Now: None absent; 0..3600 whole seconds.
    maximum_send_delay: NotRequired[int | None]

@type_check_only
class AuditRecipientDevice(TypedDict):
    """Audit recipient selected by Device object identifier."""

    kind: Literal["device"]
    object_identifier: ObjectIdentifier


@type_check_only
class AuditRecipientAddress(TypedDict):
    """Audit recipient selected by BACnet network and MAC address."""

    kind: Literal["address"]
    network_number: int
    mac_address: bytes


# A read of the Device's Audit_Notification_Recipient gives this form.
AuditRecipientInput = AuditRecipientDevice | AuditRecipientAddress


@type_check_only
class Destination(TypedDict):
    """One Recipient_List destination (``BACnetDestination``) for
    ``add_notification_forwarder(recipients=...)``.

    Unknown keys, values outside BACnet's range and malformed time tuples
    raise ValueError, an integer outside its field's type (unsigned32 for
    ``process_identifier``, unsigned8 for the bit masks and time fields)
    OverflowError, and other wrong types TypeError. A key left out gives a
    destination active every day, all day, for every transition, with
    unconfirmed notifications. A read of Recipient_List gives each
    destination in this form, with every key present.
    """

    recipient: AuditRecipientInput
    process_identifier: int
    # Bit n is BACnetDaysOfWeek bit n: 1 << 0 is Monday, 1 << 6 Sunday. Default 0x7F.
    valid_days: NotRequired[int]
    # (hour, minute, second, hundredths); defaults (0, 0, 0, 0) and (23, 59, 59, 99).
    from_time: NotRequired[tuple[int, int, int, int]]
    to_time: NotRequired[tuple[int, int, int, int]]
    issue_confirmed_notifications: NotRequired[bool]
    # Bit 0 to-offnormal, bit 1 to-fault, bit 2 to-normal. Default 0x07.
    transitions: NotRequired[int]


@type_check_only
class AuditPropertyReference(TypedDict):
    property_identifier: PropertyIdentifier
    property_array_index: NotRequired[int | None]


@type_check_only
class AuditNotificationInput(TypedDict):
    source_device: AuditRecipientInput
    operation: AuditOperation
    target_device: AuditRecipientInput
    source_timestamp: NotRequired[BACnetTimeStamp | None]
    target_timestamp: NotRequired[BACnetTimeStamp | None]
    source_object: NotRequired[ObjectIdentifier | None]
    source_comment: NotRequired[str | None]
    target_comment: NotRequired[str | None]
    invoke_id: NotRequired[int | None]
    source_user_id: NotRequired[int | None]
    source_user_role: NotRequired[int | None]
    target_object: NotRequired[ObjectIdentifier | None]
    target_property: NotRequired[AuditPropertyReference | None]
    target_priority: NotRequired[int | None]
    target_value: NotRequired[bytes | None]
    current_value: NotRequired[bytes | None]
    result: NotRequired[tuple[ErrorClass, ErrorCode] | None]


@type_check_only
class AuditNotificationRequestInput(TypedDict):
    notifications: list[AuditNotificationInput]


@type_check_only
class AuditLogQueryByTargetInput(TypedDict):
    kind: Literal["by_target"]
    target_device_identifier: ObjectIdentifier
    # Corrected BACnetSuccessFilter (RB-02/RB-20): 0 = all, 1 = successes-only,
    # 2 = failures-only. The pre-RB-02 Boolean is rejected with TypeError.
    successful_actions_only: Literal[0, 1, 2]
    target_device_address: NotRequired[AuditRecipientAddress | None]
    target_object_identifier: NotRequired[ObjectIdentifier | None]
    target_property_identifier: NotRequired[PropertyIdentifier | None]
    target_array_index: NotRequired[int | None]
    target_priority: NotRequired[int | None]
    operations: NotRequired[int | None]


@type_check_only
class AuditLogQueryBySourceInput(TypedDict):
    kind: Literal["by_source"]
    source_device_identifier: ObjectIdentifier
    # Corrected BACnetSuccessFilter (RB-02/RB-20): 0 = all, 1 = successes-only,
    # 2 = failures-only. The pre-RB-02 Boolean is rejected with TypeError.
    successful_actions_only: Literal[0, 1, 2]
    source_device_address: NotRequired[AuditRecipientAddress | None]
    source_object_identifier: NotRequired[ObjectIdentifier | None]
    operations: NotRequired[int | None]


AuditLogQueryParametersInput = AuditLogQueryByTargetInput | AuditLogQueryBySourceInput


@type_check_only
class AuditLogQueryRequestInput(TypedDict):
    audit_log: ObjectIdentifier
    query_parameters: AuditLogQueryParametersInput
    # Unsigned16 requested count (0..=65535).
    requested_count: int
    # Optional corrected Unsigned64 cursor (0..=2**64-1; RB-20).
    start_at_sequence_number: NotRequired[int | None]


BACnetDateTime = tuple[
    tuple[int, int, int, int],
    tuple[int, int, int, int],
]


@type_check_only
class AuditPropertyReferenceResult(TypedDict):
    property_identifier: PropertyIdentifier
    property_array_index: int | None


@type_check_only
class AuditNotification(TypedDict):
    """Canonical return mapping for a decoded Audit notification."""

    source_timestamp: BACnetTimeStamp | None
    target_timestamp: BACnetTimeStamp | None
    source_device: AuditRecipientInput
    source_object: ObjectIdentifier | None
    operation: AuditOperation
    source_comment: str | None
    target_comment: str | None
    invoke_id: int | None
    source_user_id: int | None
    source_user_role: int | None
    target_device: AuditRecipientInput
    target_object: ObjectIdentifier | None
    target_property: AuditPropertyReferenceResult | None
    target_priority: int | None
    target_value: bytes | None
    current_value: bytes | None
    result: tuple[ErrorClass, ErrorCode] | None


@type_check_only
class AtomicReadFileStreamResult(TypedDict):
    """What ``atomic_read_file`` returns for stream access."""

    access_method: Literal["stream"]
    end_of_file: bool
    start_position: int
    data: bytes


@type_check_only
class AtomicReadFileRecordResult(TypedDict):
    """What ``atomic_read_file`` returns for record access."""

    access_method: Literal["record"]
    end_of_file: bool
    start_record: int
    record_count: int
    records: list[bytes]


AtomicReadFileResult = Union[AtomicReadFileStreamResult, AtomicReadFileRecordResult]


@type_check_only
class AtomicWriteFileStreamResult(TypedDict):
    """What ``atomic_write_file`` returns for stream access."""

    access_method: Literal["stream"]
    start_position: int


@type_check_only
class AtomicWriteFileRecordResult(TypedDict):
    """What ``atomic_write_file`` returns for record access."""

    access_method: Literal["record"]
    start_record: int


AtomicWriteFileResult = Union[AtomicWriteFileStreamResult, AtomicWriteFileRecordResult]


@type_check_only
class AuditLogStatusDatum(TypedDict):
    kind: Literal["log_status"]
    # BACnetLogStatus, named LOG_DISABLED, BUFFER_PURGED, LOG_INTERRUPTED.
    log_status: BitString


@type_check_only
class AuditNotificationDatum(TypedDict):
    kind: Literal["audit_notification"]
    audit_notification: AuditNotification


@type_check_only
class AuditTimeChangeDatum(TypedDict):
    kind: Literal["time_change"]
    time_change: float


@type_check_only
class AuditOtherDatum(TypedDict):
    """A datum under a tag the standard doesn't assign, as received (#2483)."""

    kind: Literal["other"]
    tag: int
    constructed: bool
    data: bytes


AuditLogDatum = AuditLogStatusDatum | AuditNotificationDatum | AuditTimeChangeDatum | AuditOtherDatum


@type_check_only
class AuditLogRecord(TypedDict):
    timestamp: BACnetDateTime
    datum: AuditLogDatum


@type_check_only
class AuditLogRecordResult(TypedDict):
    sequence_number: int
    record: AuditLogRecord


@type_check_only
class AuditLogQueryAck(TypedDict):
    audit_log: ObjectIdentifier
    records: list[AuditLogRecordResult]
    no_more_items: bool


@final
class BitString:
    """A BACnet bit string (#2080): the wire form plus its bits and names.

    ``bits`` has one bool per bit, bit 0 first. ``names`` lists the set bits
    by their constant names (``"IN_ALARM"``, ``"TO_OFFNORMAL"``) when the bit
    string's type is known from where it was read, or is None when it isn't.
    Two bit strings are equal when their wire forms are; ``names`` doesn't
    take part.
    """

    def __new__(
        cls,
        unused_bits: int,
        data: bytes,
        property: Optional[PropertyIdentifier] = None,
    ) -> BitString:
        """A bit string from its wire form. With ``property``, the bits are
        named as that property's bit-string type names them (Status_Flags,
        Event_Enable, Acked_Transitions, Limit_Enable,
        Protocol_Services_Supported, Protocol_Object_Types_Supported).
        ``unused_bits`` is 0 to 7, and 0 when ``data`` is empty; anything
        else raises ValueError."""
        ...
    @property
    def unused_bits(self) -> int:
        """How many trailing bits of the final octet of ``data`` are padding."""
        ...
    @property
    def data(self) -> bytes:
        """The octets as carried on the wire."""
        ...
    @property
    def bits(self) -> list[bool]:
        """One bool per bit, bit 0 first."""
        ...
    @property
    def names(self) -> list[str] | None:
        """The set bits by name when the type is known, else None. A set bit
        without a name (a vendor or reserved position) is left out."""
        ...
    def __len__(self) -> int: ...
    def __iter__(self) -> Iterator[bool]:
        """The bits as bools, bit 0 first."""
        ...
    def __getitem__(self, index: int, /) -> bool:
        """Bit ``index`` (negative counts from the last bit); IndexError
        past the end."""
        ...
    def __repr__(self) -> str:
        """``BitString(5, b'\\xa0')``: ``eval`` rebuilds an equal value.
        ``names`` isn't shown."""
        ...
    def __eq__(self, other: object, /) -> bool: ...
    def __hash__(self) -> int: ...
    def __reduce__(self) -> tuple[Any, tuple[int, bytes, list[str] | None]]: ...


def enum_name(property: PropertyIdentifier, value: int) -> str | None:
    """The name of enumerated ``value`` as read from ``property``
    (``enum_name(PropertyIdentifier.EVENT_STATE, 3) == "HIGH_LIMIT"``), or
    None when the property's enumeration isn't known from the property alone
    (Present_Value, vendor properties) or the number has no name in it."""
    ...


@final
class PropertyReadContext:
    """The object, property and array index the ACK of a ReadProperty or
    ReadPropertyMultiple named, which can differ from the request (a
    wildcard Device instance names the device's own). It holds no octets:
    decode a value's ``.octets``. A primitive's ``.octets`` are a
    re-encoding, so the device's character set and any non-minimal integer
    form are not kept. A value class: equal when all three fields are,
    hashable, and it copies and pickles on its own."""

    @property
    def object_id(self) -> ObjectIdentifier: ...
    @property
    def property_id(self) -> int: ...
    @property
    def array_index(self) -> int | None: ...


@final
class PropertyDecodeResult:
    """What ``decode_property_as`` made of some octets: ``value`` (with
    ``value_names`` when names were given) when ``status`` is ``"decoded"``,
    otherwise a ``diagnostic``. ``raw`` is the input, kept in every case.
    A value class: equal when every field is, hashable, and it copies and
    pickles."""

    @property
    def status(self) -> Literal["decoded", "type_mismatch", "unsupported_encoding", "malformed", "limit_exceeded"]: ...
    @property
    def value(self) -> PropertyValue | None: ...
    @property
    def raw(self) -> bytes: ...
    @property
    def diagnostic(self) -> str | None: ...
    @property
    def value_names(self) -> tuple[str | None, ...] | None: ...


def decode_property_as(
    octets: bytes,
    datatype: Literal[
        "null", "boolean", "unsigned", "signed", "real", "double",
        "octet_string", "character_string", "bit_string", "enumerated",
        "date", "time", "object_identifier",
    ],
    shape: Literal["scalar", "array", "list"] = "scalar",
    *,
    array_index: int | None = None,
    array_length: int | None = None,
    value_names: Mapping[int, str] | None = None,
) -> PropertyDecodeResult:
    """Decode application-tagged property value octets (a value's
    ``.octets``) as the primitive ``datatype`` (a ``PropertyValue.tag``
    name) and ``shape`` the caller declares, for a vendor property whose
    datatype the stack does not know. A whole array or list is a list at
    every length; ``array_index=0`` reads an array's count as ``unsigned``.
    ``value_names`` maps integer values to names for ``value_names`` on the
    result. The result's ``status`` is ``"decoded"``, ``"type_mismatch"``
    (the octets' tag or shape differs from the declaration, context-tagged
    or constructed content included), ``"unsupported_encoding"`` (an
    encoding the value model cannot hold: a character set it does not
    convert, or an integer wider than it keeps, minimal or not; a
    non-minimal integer that fits decodes), ``"malformed"`` (any other
    broken encoding, reserved application tags 13 to 15 included) or
    ``"limit_exceeded"`` (the depth or node bound). An invalid declaration
    raises ValueError."""
    ...


@final
class PropertyValue:
    """A decoded BACnet property value with tag and Python-native value.

    Create values using the static constructors::

        PropertyValue.null()
        PropertyValue.boolean(True)
        PropertyValue.unsigned(42)
        PropertyValue.real(3.14)
        PropertyValue.character_string("hello")
        PropertyValue.object_identifier(oid)

    A read result (``read_property``, ``read_property_multiple``, a
    ``CovNotification`` value and ``BACnetServer.read_property``) keeps every
    element of the value; only broken framing raises:

    - A constructed property with a typed form reads typed. A whole read of
      a collection is a ``list`` of its elements, an indexed read one
      element, and a read of a single value that element, tagged with its
      production. Where the binding also takes the property as a typed
      value, the form is that value's. The properties and forms (see
      docs/python-api.md, "Typed constructed values"): Recipient_List
      (``"destination"``: a ``Destination`` with every key), Port_Filter
      (``"port_permission"``: ``(port_id, enabled)``), a Group's
      List_Of_Group_Members (``"read_access_specification"``:
      ``(object_id, [(property_id, array_index), ...])``) and Present_Value
      (``"read_access_result"``: a ``ReadAccessResult``), a Command's Action
      (``"action_list"``: a list of ``ActionCommand`` with every key), the
      object reference lists and Accompaniment
      (``"device_object_reference"``: an ``ObjectIdentifier``, or
      ``(device, object)``), Supported_Formats
      (``"authentication_factor_format"``), Authentication_Policy_List
      (``"authentication_policy"``: an ``AuthenticationPolicy``), Stages
      (``"stage_limit_value"``: ``(limit, values, deadband)``), Access Rights
      rules (``"access_rule"``:
      an ``AccessRule`` with every key), property reference lists and the
      single Trend Log Log_DeviceObjectProperty or Averaging and Event
      Enrollment Object_Property_Reference
      (``"device_object_property_reference"``: a
      ``DeviceObjectPropertyReference`` with every key),
      Event_Algorithm_Inhibit_Ref (``"object_property_reference"``: the same
      mapping without ``device_identifier``), a Global Group's
      Present_Value (``"property_access_result"``),
      Audit_Notification_Recipient (``"recipient"``: an
      ``AuditRecipientInput``), Weekly_Schedule (``"daily_schedule"``),
      Exception_Schedule (``"special_event"``), Effective_Period
      (``"date_range"``), Date_List (``"calendar_entry"``), timestamps
      (``"timestamp"``: a ``BACnetTimeStamp``), Active_COV_Subscriptions
      (``"cov_subscription"``), Device_Address_Binding
      (``"address_binding"``: ``device_identifier``, ``network_number`` and
      ``mac_address``), Value_Source and Value_Source_Array
      (``"value_source"``), an Accumulator's Scale (``"scale"``: a
      ``float`` or an ``int``) and Prescale (``"prescale"``: ``(multiplier,
      modulo_divide)``), Load Control's Requested_Shed_Level,
      Expected_Shed_Level and Actual_Shed_Level (``"shed_level"``: a mapping
      of ``kind``, ``percent``, ``level`` or ``amount``, and ``value``), an
      Access Point's Access_Event_Authentication_Factor and a Credential
      Data Input's Present_Value (``"authentication_factor"``:
      ``(format_type, format_class, value)``, what
      ``report_access_event_local`` and ``report_credential_read_local``
      take), and an Event Enrollment's Event_Parameters
      (``"event_parameter"``: a mapping whose ``kind`` names the algorithm;
      see docs/python-api.md), and a Network Port's
      BBMD_Broadcast_Distribution_Table (``"bdt_entry"``: a ``BdtEntry``)
      and BBMD_Foreign_Device_Table (``"fdt_entry"``: an ``FdtEntry``, as
      ``read_fdt`` gives it). A whole read of those two is tagged ``"bdt"``
      or ``"fdt"``, not ``"list"``, empty ones included (#2690);
      ``PropertyValue.bdt(rows)`` builds a BDT to write from rows (#2710),
      and the FDT is read-only. A Network Port's FD_BBMD_Address and
      BACnet_IP_Global_Address read as ``"host_n_port"``: the address text
      a ``BdtEntry`` gives its BBMD, ``None`` for no host (#2710). Access_Event_Time and
      Last_Restore_Time read as ``"timestamp"``, and Subordinate_List as a list of
      ``"device_object_reference"``. Tags elements are ``"name_value"``
      mappings with ``"name": str`` and ``"value": None | PropertyValue``. Semantic tags
      have ``None``; valued NULL is ``PropertyValue.null()``. Date and Time
      are separate primitive values, not a combined pair. Whole Tags reads
      are lists, indexed reads one element, and index zero an unsigned count.
      Each element keeps its octets, so the value
      writes back unchanged, and equality compares those octets: two
      encodings of the same entry are unequal. A value that isn't those
      elements, to the last octet, follows the rules below.
    - Other content with a context tag (a Lighting Output's
      Lighting_Command, a vendor's proprietary property) is ``tagged``
      (#2618): ``value`` is the tree of its tags, a list of ``TagNode``, and
      ``octets`` are the octets exactly as served, so a write sends them
      back unchanged. Every tag reads without the property's datatype
      (Clause 20.2.1.6); a context-tagged primitive's contents stay
      ``bytes``, since only the property's datatype says what they are.
    - Content this type has no form for (a UCS-4, DBCS or JIS string, bad
      UTF-8, an ENUMERATED past 32 bits, anywhere in the value), or a tree
      past the decoder's 10,000 elements, is ``application_data`` holding
      the octets exactly as served.
    - A whole read (no ``array_index``) of a property the stack's
      classification table marks as an array or list on that object type
      (every BACnetARRAY and BACnetLIST of the 2020 object tables) is a
      ``list`` at every length, 0 and 1 included. A DateTime Value or
      DateTime Pattern Value's Priority_Array is such a list of 16 slots: a
      set slot, the date-time choice under context tag 1, is
      ``application_data`` whose ``.value`` is ``[date, time]`` (#2098).
    - Any other read is the bare value when it holds one element, and a
      ``list`` in wire order when it holds none or several (a date-time is
      a date and then a time). An indexed read is one element under these
      rules: ``Port_Filter[2]`` is a port_permission, ``Event_Time_Stamps[1]``
      a timestamp.

    Two values are equal when they have the same tag and value: numbers
    compare as numbers (``real(0.0) == real(-0.0)``, and a NaN equals
    nothing), a list item by item, and a typed read by its octets and
    element production. Equal values hash alike.

    ``copy.copy``, ``copy.deepcopy`` and ``pickle`` (every protocol) rebuild
    an equal value through the constructor its ``tag`` names, a list from
    its items as PropertyValues, and a typed constructed element from the
    octets it was read from.
    """

    @staticmethod
    def null() -> PropertyValue: ...
    @staticmethod
    def boolean(value: bool) -> PropertyValue: ...
    @staticmethod
    def unsigned(value: int) -> PropertyValue: ...
    @staticmethod
    def signed(value: int) -> PropertyValue: ...
    @staticmethod
    def real(value: float) -> PropertyValue: ...
    @staticmethod
    def double(value: float) -> PropertyValue: ...
    @staticmethod
    def character_string(value: str) -> PropertyValue: ...
    @staticmethod
    def octet_string(value: bytes) -> PropertyValue: ...
    @staticmethod
    def enumerated(value: int) -> PropertyValue: ...
    @staticmethod
    def object_identifier(oid: ObjectIdentifier) -> PropertyValue: ...
    @staticmethod
    def date(year: int, month: int, day: int, day_of_week: int) -> PropertyValue:
        """Create a Date value, in the form ``.value`` reads it back.

        ``year`` is the full year, 1900..2154, or 255 for unspecified; any
        other year raises ValueError. Use 255 for any other unspecified
        field."""
        ...
    @staticmethod
    def time(hour: int, minute: int, second: int, hundredths: int) -> PropertyValue:
        """Create a Time value. Use 255 for unspecified fields."""
        ...
    @staticmethod
    def bit_string(unused_bits: int, data: bytes) -> PropertyValue:
        """Create a BitString value."""
        ...
    @staticmethod
    def list(items: list[PropertyValue]) -> PropertyValue:
        """Create a List (array) value from a list of PropertyValue items.
        Items that are all elements of one typed constructed collection (from
        indexed reads) make that collection, equal to its whole read. Lists
        nest at most 32 deep, the decoder's nesting limit; a deeper one
        raises ValueError."""
        ...
    @staticmethod
    def application_data(bytes: bytes) -> PropertyValue:
        """Create an ApplicationData value from pre-encoded application-layer bytes (e.g. a framed BACnetEventParameter)."""
        ...
    @staticmethod
    def tagged(octets: bytes) -> PropertyValue:
        """The value ``octets`` encode, as their tags: what a read of a value
        with no typed form and a context tag gives (#2618). ``value`` is a
        list of ``TagNode``; the octets are kept as given, so a write sends
        them unchanged. Octets that don't read as tagged elements (cut short,
        a closing tag that closes nothing, opening tags nested past 32, more
        than 10,000 elements), or hold an application value this type has no
        form for, raise ValueError. A ``list`` of tagged values keeps its
        items tagged."""
        ...
    @staticmethod
    def bdt(rows: Iterable[BdtEntry]) -> PropertyValue:
        """A Network Port's BBMD_Broadcast_Distribution_Table to write,
        built from rows in the form a whole read of it gives (#2710): each
        a ``BdtEntry`` mapping, ``address`` as ``"ip:port"``,
        ``"[v6]:port"`` or ``"name:port"`` and ``broadcast_mask`` dotted
        text, ``None`` or left out. Each row is encoded with the stack's BDT
        entry codec; the value is tagged ``"bdt"`` and ``.value`` gives the
        rows back, so ``PropertyValue.bdt(read.value)`` equals a read the
        stack could have encoded.

        The entry form gives a B/IP BBMD a mask and a B/IPv6 one none; the
        builder encodes each row's mask as given, whatever its address, and
        leaves the rule to the device the table is written to. This stack's
        own B/IP BBMD refuses, when the table is written (WriteProperty
        VALUE_OUT_OF_RANGE), a row that names its BBMD by host name or IPv6
        address, or that has no mask.

        A row the entry can't hold raises ValueError naming it
        (``rows[2]: ...``): an ``address`` that is ``None`` or missing (the
        list holds no entry without a host), a port that isn't plain decimal
        from 0 to 65535 (no sign, no leading zero), an IPv6 address without
        brackets or with a zone, a host that is neither an IPv4 address nor
        a host name (RFC 1123 labels, at most 253 octets, not digits and
        dots alone, the rule ``ForeignDevice`` targets follow), a mask that
        isn't four dotted octets, or another key. A row of the wrong type
        raises TypeError. A read can show a name that rule refuses (one with
        a colon, say): write such a table back as the read value itself.
        A 2020 BBMD takes its BDT this way, through WriteProperty and an
        ACTIVATE_CHANGES reinitialize; ``BACnetClient.write_bdt`` stays the
        path for an older one."""
        ...

    @property
    def tag(self) -> str:
        """Type tag: 'null', 'boolean', 'unsigned', 'signed', 'real', 'double',
        'octet_string', 'character_string', 'bit_string', 'enumerated',
        'date', 'time', 'object_identifier', 'list', 'application_data',
        'tagged' (a value read as its tags, ``value`` a list of ``TagNode``),
        'bdt' or 'fdt' (a whole Network Port BDT or FDT, ``value`` a list of
        ``BdtEntry`` or ``FdtEntry``), or one typed constructed element:
        'destination', 'port_permission', 'read_access_specification', 'read_access_result', 'action_list',
        'device_object_reference', 'authentication_factor_format',
        'stage_limit_value', 'access_rule', 'device_object_property_reference',
        'object_property_reference', 'property_access_result', 'recipient', 'daily_schedule',
        'special_event', 'calendar_entry', 'date_range', 'timestamp',
        'cov_subscription', 'value_source', 'scale', 'prescale',
        'address_binding', 'shed_level', 'authentication_factor',
        'event_parameter', 'bdt_entry', 'fdt_entry', 'host_n_port',
        'sc_hub_connection', 'sc_hub_function_connection',
        'sc_direct_connection', 'sc_failed_connection_request', 'health'."""
        ...

    @property
    def value(self) -> Any:
        """The Python-native value (int, float, str, bytes, bool, dict, tuple,
        ObjectIdentifier, BitString, list, or None); ``application_data`` is ``bytes``
        (except a DateTime Value's set Priority_Array slot, ``[date, time]``),
        ``tagged`` a list of ``TagNode``, ``bdt`` a list of ``BdtEntry``,
        ``fdt`` a list of ``FdtEntry``, ``host_n_port`` the address text
        (``"ip:port"``, ``"[v6]:port"`` or ``"name:port"``, ``None`` for no
        host), a BACnet/SC port's status rows and health an
        ``ScHubConnection``, ``ScHubFunctionConnection``,
        ``ScDirectConnection``, ``ScFailedConnectionRequest`` or ``Health``
        (a list of them for a whole list), and a typed constructed element the
        form its typed write takes, or the form docs/python-api.md gives it. A date is ``(year, month, day,
        day_of_week)`` with the full year, or 255 for an unspecified year,
        as in every other date the binding reads. A bit string is a
        ``BitString``, named when the value was read from a property of
        known bit-string type."""
        ...

    @property
    def name(self) -> str | None:
        """The name of an enumerated value read from a property whose
        enumeration is known (``"HIGH_LIMIT"`` for an Event_State of 3), else
        None. ``value`` stays the number. Values built with the constructors
        carry no property, so their name is None; copies and pickles of a
        read value keep it."""
        ...

    @property
    def read_context(self) -> PropertyReadContext | None:
        """The object, property and array index the ACK named, for a value
        a network ``read_property`` or ``read_property_multiple`` returned;
        None for any other value (local reads, COV values, Group members,
        values you build). It takes no part in equality, hashing or
        ``repr``; copies and pickles keep it."""
        ...

    @property
    def octets(self) -> bytes:
        """The value's octets as a write of it carries them. For a read
        value, a ``tagged`` or ``application_data`` value and a typed
        constructed element hold the octets exactly as received, and a whole
        typed collection its elements' back to back. A primitive (or a list
        of them) is re-encoded from its decoded value in the shortest form,
        so it decodes to the same value but can differ from what the device
        sent (an integer with leading zero octets, a character string in
        UCS-2 or ISO 8859-1 comes back as UTF-8). Raises ValueError for a
        value that doesn't encode."""
        ...

    def __repr__(self) -> str: ...
    def __eq__(self, other: object, /) -> bool: ...
    def __hash__(self) -> int: ...


@final
class TagNode:
    """One tagged element of a value read as its tags (#2618), frozen:
    ``PropertyValue.tagged`` values hold a list of them.

    BACnet tags read without knowing a value's datatype (Clause 20.2.1.6):
    an application tag names its datatype, every primitive gives its length,
    and a constructed element sits between an opening and a closing tag of
    one number. A context tag's meaning is the property's to say, so a
    context-tagged primitive keeps its contents as ``bytes``.

    Two nodes are equal when they hold the same octets, and equal nodes hash
    alike. ``copy`` and ``pickle`` rebuild a node from its octets.
    """

    @property
    def tag_class(self) -> Literal["application", "context"]:
        """The tag's class (Clause 20.2.1.1)."""
        ...
    @property
    def tag_number(self) -> int:
        """The tag number, 0 to 254: an application tag's datatype (0 NULL,
        1 BOOLEAN, 2 Unsigned, 3 Signed, 4 REAL, 5 Double, 6 OCTET STRING, 7
        CharacterString, 8 BIT STRING, 9 ENUMERATED, 10 Date, 11 Time, 12
        BACnetObjectIdentifier; Clause 20.2.1.4), or a context tag's field."""
        ...
    @property
    def constructed(self) -> bool:
        """Whether it is the members between an opening and a closing tag
        (Clause 20.2.1.3.2)."""
        ...
    @property
    def value(self) -> PropertyValue | bytes | list[TagNode]:
        """An application primitive's ``PropertyValue`` (the value a bare
        read of it gives, without names from a property), a context
        primitive's contents as ``bytes``, or a constructed element's
        members."""
        ...
    @property
    def octets(self) -> bytes:
        """The element's octets exactly as read: its tag and contents, or its
        opening tag through its closing tag."""
        ...
    def __repr__(self) -> str:
        """A short description, not code: ``<TagNode application 4 real
        1.5>``, ``<TagNode context 0, 1 octet>`` or ``<TagNode context 1
        constructed, 3 members>``. A long value is cut short, and contents
        are counted, not shown."""
        ...
    def __eq__(self, other: object, /) -> bool: ...
    def __hash__(self) -> int: ...


@final
class DiscoveredDevice:
    """A device discovered via Who-Is / I-Am."""

    @property
    def object_identifier(self) -> ObjectIdentifier: ...

    @property
    def mac_address(self) -> bytes:
        """The MAC the I-Am came from: IPv4 and port on B/IP, the
        3-octet VMAC on B/IPv6, the station on MS/TP."""
        ...

    @property
    def max_apdu_length(self) -> int: ...

    @property
    def segmentation_supported(self) -> Segmentation: ...

    @property
    def vendor_id(self) -> int: ...

    @property
    def seconds_since_seen(self) -> float:
        """Seconds since the device was last heard from when this object was
        made: its latest I-Am, or its latest answer to one of this client's
        confirmed requests."""
        ...

    @property
    def source_network(self) -> Optional[int]: ...

    @property
    def source_address(self) -> Optional[bytes]: ...

    def __repr__(self) -> str: ...


@final
class Inventory223Experimental:
    """A device's objects as the experimental Standard 223 export read them
    (``BACnetClient.export_223_experimental``). Device text is kept exactly
    as the device sent it. Refuses ``copy`` and ``pickle``."""

    @property
    def device_instance(self) -> int:
        """The device instance."""
        ...

    @property
    def device_name(self) -> Optional[str]:
        """The Device object's Object_Name, exactly as the device sent it;
        None when it couldn't be read."""
        ...

    @property
    def objects(self) -> tuple[Object223Experimental, ...]:
        """The objects read, in Object_List order, as a tuple."""
        ...

    @property
    def stopped(self) -> Optional[str]:
        """Why the reading stopped early, None when it didn't: a request to the
        device timed out or its link failed while its objects were being
        read, so the objects after that point are missing."""
        ...

    def to_turtle(
        self, base_iri: Optional[str] = None, write_priority: Optional[int] = None
    ) -> str:
        """The inventory as Turtle. ``base_iri`` defaults to
        ``http://example.org/bacnet/``; each device's nodes go under
        ``<base_iri>device-<instance>/``. ``write_priority`` (1 to 16) goes in
        the reference of every commandable point. A bad base IRI or a
        priority outside 1 to 16 raises ValueError saying which rule failed;
        a priority outside 0 to 255 raises OverflowError."""
        ...

    def __repr__(self) -> str: ...


@final
class Object223Experimental:
    """One object of an ``Inventory223Experimental``: a point, or an object
    whose read failed, which has only its identifier and ``error``."""

    @property
    def object_identifier(self) -> ObjectIdentifier:
        """The object."""
        ...

    @property
    def name(self) -> Optional[str]:
        """Its Object_Name; None when its read failed."""
        ...

    @property
    def description(self) -> Optional[str]:
        """Its Description; None when it has none or couldn't be read."""
        ...

    @property
    def units(self) -> Optional[EngineeringUnits]:
        """The Units of an analog object or an integer value; None for other
        objects or when its read failed."""
        ...

    @property
    def number_of_states(self) -> Optional[int]:
        """A multi-state object's Number_Of_States; None for other objects or
        when its read failed."""
        ...

    @property
    def state_texts(self) -> list[str]:
        """A multi-state object's State_Text, state 1 first; empty for other
        objects, when it has none or when its read failed. An entry that
        wasn't a string is ""."""
        ...

    @property
    def commandable(self) -> bool:
        """Whether it has a Priority_Array: always for an output, and for a
        value when the device gave one. The Turtle makes such a point
        actuatable."""
        ...

    @property
    def error(self) -> Optional[str]:
        """Why its read failed, None when it didn't: the device's error, which
        names the property when the object lacked its Object_Name, the Units
        of an analog object or an integer value, or a multi-state object's
        Number_Of_States. The Turtle skips such an object."""
        ...

    def __repr__(self) -> str: ...


@final
class Value:
    """One value a high-level call read or sent (#2561): typed (``value``),
    as text (``text``), as plain data (``data``) and as octets (``raw``).

    A value class: two are equal when they hold the same octets, text and
    data (what they are a value of isn't compared), equal values hash
    alike, comparing with anything else gives NotImplemented, and one
    copies and pickles. It keeps nothing of the client or
    the device it came from. ``value`` is the typed Python form, so there
    are no ``as_float``-style accessors: ``reading.value.value`` is the
    float, int, str or other value itself."""

    @property
    def value(self) -> PropertyValue:
        """The value as a ``PropertyValue``, shaped as ``read_property`` of
        the same property returns it (a Priority_Array slot as a read of
        that slot by its index)."""
        ...

    @property
    def text(self) -> str:
        """The value as text, as the ``bacnet`` tool writes it: every digit
        of a number, a state or enumeration by its name (``"active"``),
        ``"null"`` for NULL, a string in double quotes with a quote in it
        as ``\\"``, a backslash as ``\\\\`` and a control or invisible
        format character as ``\\u{..}``, its code in hex, so ``write``
        reads it back. A ``read_many`` that reads the object's units
        or state texts in the same call names them (``"21.5 °C"``,
        ``"2 (Heat)"``); a single ``read`` names neither."""
        ...

    @property
    def data(self) -> Any:
        """The value as plain data, the shape of the ``bacnet`` tool's JSON:
        None, a bool, an int, a float (a REAL as the shortest decimal that
        reads back as it) or a str, or a dict or list of them; an
        enumeration is ``{"value": 1, "name": "active"}``. A new copy each
        time."""
        ...

    @property
    def raw(self) -> bytes:
        """The value's octets as the device sent them, or as a write sends
        them: application-tagged."""
        ...

    def __str__(self) -> str:
        """``text``."""
        ...

    def __repr__(self) -> str: ...
    def __eq__(self, other: object, /) -> bool: ...
    def __hash__(self) -> int: ...


@final
class Reading:
    """One property as a bulk read read it (#2561): ``value``, or ``error``
    when the device gave none. Exactly one of the two is None. Refuses
    ``copy`` and ``pickle``; its ``value`` copies and pickles."""

    @property
    def object_id(self) -> ObjectIdentifier:
        """The object read."""
        ...

    @property
    def property_id(self) -> PropertyIdentifier:
        """The property read."""
        ...

    @property
    def array_index(self) -> Optional[int]:
        """The array element read, None for the whole property."""
        ...

    @property
    def value(self) -> Optional[Value]:
        """The value; None when the device gave none (see ``error``)."""
        ...

    @property
    def error(self) -> Optional[BacnetError]:
        """Why the device gave no value, as the exception a typed read of
        the property would raise, never raised here: a
        ``BacnetProtocolError`` with ``error_class`` and ``error_code`` for
        an unknown property or object, a reject or abort error, or a
        ``BacnetError`` for an answer that left the property out. None when
        the device gave a value."""
        ...

    @property
    def text(self) -> Optional[str]:
        """The value's text; None when the device gave no value."""
        ...

    @property
    def ok(self) -> bool:
        """True when the device gave a value."""
        ...

    def __repr__(self) -> str: ...


@final
class Readings:
    """What ``Device.read_many`` or ``Device.read_object`` read (#2561): a
    ``Reading`` each property, in the order asked for, and whether the
    device stopped answering part way. Iterating it gives the readings;
    ``len`` and an index work too. Refuses ``copy`` and ``pickle``."""

    @property
    def readings(self) -> tuple[Reading, ...]:
        """The readings, in the order asked for; after ``stopped``, those
        read before the device stopped answering."""
        ...

    @property
    def via(self) -> Optional[Literal["rpm", "rp", "mixed"]]:
        """How the values were read: ``"rpm"`` (ReadPropertyMultiple),
        ``"rp"`` (ReadProperty each) or ``"mixed"``; None when nothing was
        read."""
        ...

    @property
    def stopped(self) -> Optional[BacnetError]:
        """Set when the read ended after it began: the device stopped
        answering (the ``BacnetTimeoutError`` or ``BacnetTransportError`` a
        single read would have raised), or the client's own link failed a
        later request (a ``BacnetError``). Never raised here. The
        properties after ``readings`` weren't read. Always None for
        ``read_object``."""
        ...

    def get(
        self,
        object: ObjectIdentifier | str,
        property: PropertyIdentifier | str | None = None,
        *,
        index: Optional[int] = None,
    ) -> Optional[Reading]:
        """The first reading of ``property`` of ``object`` (its
        Present_Value when ``property`` is left out), in the forms
        ``Device.read`` takes; None when the read holds none."""
        ...

    def __len__(self) -> int: ...
    def __iter__(self) -> Iterator[Reading]: ...
    def __getitem__(self, index: int, /) -> Reading: ...
    def __repr__(self) -> str: ...


@final
class ObjectList:
    """A device's Object_List as read (``Device.objects``, #2561).
    Iterating it gives the ``ObjectIdentifier``s; ``len``, an index and
    ``in`` (an ``ObjectIdentifier`` or text such as ``"ai:1"``) work too.
    Refuses ``copy`` and ``pickle``."""

    @property
    def objects(self) -> tuple[ObjectIdentifier, ...]:
        """The objects, in the device's order."""
        ...

    @property
    def indexed(self) -> bool:
        """True when the list was read an element at a time, because the
        device couldn't send it in one answer."""
        ...

    @property
    def stopped(self) -> Optional[str]:
        """Why an element-by-element read ended early, as text; None when
        the whole list was read. ``objects`` then holds the elements before
        it."""
        ...

    def __len__(self) -> int: ...
    def __iter__(self) -> Iterator[ObjectIdentifier]: ...
    def __getitem__(self, index: int, /) -> ObjectIdentifier: ...
    def __contains__(self, object: ObjectIdentifier | str, /) -> bool: ...
    def __repr__(self) -> str: ...


@final
class DeviceSummary:
    """A device's summary (``Device.summary``, #2561): its instance, and
    the Device object's identifying properties (name, vendor, model,
    firmware, protocol revision, what it supports). Refuses ``copy`` and
    ``pickle``."""

    @property
    def instance(self) -> int:
        """The device instance."""
        ...

    @property
    def name(self) -> Optional[str]:
        """The device's Object_Name with control characters removed, for
        display; None when the device gave none. Text the device supplied."""
        ...

    @property
    def readings(self) -> Readings:
        """The properties read: one the device refused has its ``error``
        set."""
        ...

    def value(self, property: PropertyIdentifier | str) -> Optional[Value]:
        """The ``Value`` of ``property`` of the Device object
        (``"vendor-name"``, ``PropertyIdentifier.MODEL_NAME``); None when
        the summary doesn't read it or the device gave none."""
        ...

    def __repr__(self) -> str: ...


@final
class Point:
    """One object of a device as ``Device.inventory`` and ``Device.points``
    read it (#2561): where it is, what it is called, its units or state
    texts, whether it takes commands, and what else the options read.

    A field is None when the object's type has no such property, the
    object lacks an optional one, the options didn't ask for it, or its
    read failed, which ``problems`` then lists. Text the device supplied
    (``name``, ``description``, ``device_type``, ``profile_name``,
    ``active_text``, ``inactive_text``, ``state_texts``) is exactly as it
    sent it: clean it before showing it. Frozen; compares by identity and
    refuses ``copy`` and ``pickle``, as the other read results do; its
    ``Value``s copy and pickle."""

    @property
    def address(self) -> str:
        """Where the device answers, as text ``BACnetClient.device`` reads
        back."""
        ...

    @property
    def device_instance(self) -> int:
        """The device's instance."""
        ...

    @property
    def object_id(self) -> ObjectIdentifier:
        """The object."""
        ...

    @property
    def name(self) -> Optional[str]:
        """Its Object_Name. Text the device supplied, exactly as sent."""
        ...

    @property
    def description(self) -> Optional[str]:
        """Its Description. Text the device supplied, exactly as sent."""
        ...

    @property
    def device_type(self) -> Optional[str]:
        """Its Device_Type, read with ``details``. Text the device
        supplied."""
        ...

    @property
    def profile_name(self) -> Optional[str]:
        """Its Profile_Name, read with ``details``. Text the device
        supplied."""
        ...

    @property
    def units(self) -> Optional[EngineeringUnits]:
        """Its Units, for the types that have them."""
        ...

    @property
    def units_text(self) -> Optional[str]:
        """Its Units as the ``bacnet`` tool writes them
        (``"degrees-celsius"``); a unit without a name as its number."""
        ...

    @property
    def active_text(self) -> Optional[str]:
        """A binary object's Active_Text. Text the device supplied."""
        ...

    @property
    def inactive_text(self) -> Optional[str]:
        """A binary object's Inactive_Text. Text the device supplied."""
        ...

    @property
    def state_texts(self) -> tuple[str, ...]:
        """A multi-state object's State_Text, state 1 first; empty for
        other types. Text the device supplied; an entry that wasn't a
        string is ``""`` and a problem."""
        ...

    @property
    def number_of_states(self) -> Optional[int]:
        """A multi-state object's Number_Of_States."""
        ...

    @property
    def commandable(self) -> bool:
        """Whether its Present_Value takes command priorities: always for
        an output, and for a value object when it has a Priority_Array.
        False beside a Priority_Array problem means the device wouldn't
        say."""
        ...

    @property
    def relinquish_default(self) -> Optional[Value]:
        """Its Relinquish_Default, read with ``settings``."""
        ...

    @property
    def cov_increment(self) -> Optional[Value]:
        """Its COV_Increment, read with ``settings``."""
        ...

    @property
    def min_present_value(self) -> Optional[Value]:
        """Its Min_Pres_Value, read with ``settings``."""
        ...

    @property
    def max_present_value(self) -> Optional[Value]:
        """Its Max_Pres_Value, read with ``settings``."""
        ...

    @property
    def polarity(self) -> Optional[Value]:
        """A Binary Input's or Output's Polarity, read with ``settings``."""
        ...

    @property
    def present_value(self) -> Optional[Value]:
        """Its Present_Value, read with ``values``; its text names the
        units or the state (``"72.5 °F"``)."""
        ...

    @property
    def command_priority(self) -> Optional[Value]:
        """The priority in control of a commandable object's
        Present_Value, read with ``values``: 1 to 16, or NULL when
        Relinquish_Default applies."""
        ...

    @property
    def status_flags(self) -> Optional[Value]:
        """Its Status_Flags, read with ``values``."""
        ...

    @property
    def event_state(self) -> Optional[Value]:
        """Its Event_State, read with ``values``."""
        ...

    @property
    def reliability(self) -> Optional[Value]:
        """Its Reliability, read with ``values``."""
        ...

    @property
    def problems(self) -> tuple[tuple[PropertyIdentifier, BacnetError], ...]:
        """The properties asked for that gave no usable value, in the order
        asked, as ``(property, error)`` pairs: the exception a typed read of
        it would raise (a ``BacnetProtocolError`` with ``error_code``), or
        a ``BacnetError`` saying what was wrong with the value the device
        gave; never raised. An optional property the object lacks is no
        problem."""
        ...

    def problem(self, property: PropertyIdentifier | str) -> Optional[BacnetError]:
        """The problem with ``property``, None when it had none."""
        ...

    def __repr__(self) -> str: ...


@final
class Inventory:
    """What ``Device.inventory`` read (#2561): the device's summary and a
    ``Point`` for each object of the types asked for, in Object_List
    order; when the device went silent part way, why (``stopped``) and
    which objects weren't read (``unread``). Iterating it gives the
    points; ``len`` and an index work on it. Frozen; compares by identity
    and refuses ``copy`` and ``pickle``, as a ``Point`` does."""

    @property
    def address(self) -> str:
        """Where the device answers, as text ``BACnetClient.device`` reads
        back."""
        ...

    @property
    def summary(self) -> DeviceSummary:
        """The device's summary, as ``Device.summary()`` reads it. Its
        ``name`` is cleaned for display, where the Device object's
        ``Point.name`` is the device's text exactly as sent."""
        ...

    @property
    def cov_support(self) -> Literal["unknown", "not-offered", "offered", "accepted", "refused"]:
        """What is known of the device's COV support, as
        ``Device.cov_support()`` says it: from the services the summary
        lists, or from what this client's subscriptions met."""
        ...

    @property
    def points(self) -> tuple[Point, ...]:
        """The points read, in Object_List order."""
        ...

    @property
    def unread(self) -> tuple[ObjectIdentifier, ...]:
        """The objects of the types asked for that weren't read because the
        device stopped answering, in Object_List order; empty when it
        didn't."""
        ...

    @property
    def stopped(self) -> Optional[BacnetError]:
        """Set when the device went silent, or the way to it failed, while
        its objects were being read: the ``BacnetTimeoutError`` or other
        error a single read would have raised, unraised. ``points`` holds
        what was read before it."""
        ...

    def point(self, object: ObjectIdentifier | str) -> Optional[Point]:
        """The point of ``object``, None when it wasn't read."""
        ...

    def __len__(self) -> int: ...
    def __iter__(self) -> Iterator[Point]: ...
    def __getitem__(self, index: int, /) -> Point: ...
    def __repr__(self) -> str: ...


@final
class PointIterator:
    """A device's points, read as they are iterated: what ``await
    device.points(...)`` returns (#2561). Each ``__anext__`` gives the
    next ``Point``, reading the next batch of objects (one request while
    the device takes ReadPropertyMultiple) once the last batch's points
    are out. A device that stops answering raises from ``__anext__`` once
    the points read before it are out, and iterating again tries the first
    object not read again. A cancel that lands while a point is on its way
    puts it back: the next ``__anext__`` returns it first. Concurrent
    ``__anext__`` calls complete one at a time, each with the next point.
    After the client's ``stop()``, the points already read come out first,
    then ``__anext__`` raises ``RuntimeError``. Frozen; compares by
    identity and refuses ``copy`` and ``pickle``, as a ``Point`` does."""

    @property
    def objects(self) -> tuple[ObjectIdentifier, ...]:
        """The objects it reads, in order: the Object_List's of the types
        asked for, or those named, each once."""
        ...

    def __len__(self) -> int: ...
    def __aiter__(self) -> PointIterator: ...
    def __anext__(self) -> Awaitable[Point]: ...
    def __repr__(self) -> str: ...


@final
class Watch:
    """A watch of a device's points: what ``await device.watch(points)``
    returns (#2561). An async iterator of ``WatchUpdate``s, each point's
    latest value and how its watch goes; ``async with`` closes it on the
    way out.

    The watch runs on one of its client's watch hubs, which every watch of
    the same settings (``lifetime_ms``, ``poll_interval_ms``,
    ``subscribe``) shares (#2603): a point two of them hold is one
    subscription. Each point is read, then subscribed for COV for
    ``lifetime_ms`` at a time and renewed before each lifetime ends; a point the device won't
    subscribe, or every point when ``subscribe`` is False, is polled with
    the device's other polled points. An update comes with each value read
    or notified and each change of a point's state. A consumer that falls
    behind gets one update a point, with its latest value and state, never
    a queue of old ones (``folded`` counts the changes folded away). A
    cancel that lands while an update is on its way puts it back: the next
    ``__anext__`` returns it first. Concurrent ``__anext__`` calls complete
    one at a time, each with the next update. ``add`` and ``remove``
    change the points while another task iterates. The watch never ends on
    its own, even when a point is given up or every point removed.

    A watch of a handle made from an instance (``follows``) follows its
    device (#2795): once the watch's own reads find the device at another
    address and its old one no longer answering as it, the points move
    there, each update saying so (``WatchUpdate.moved``) and where it is
    watched (``WatchUpdate.address``). An announcement alone moves nothing.
    A watch of a handle made from an address stays there, and one given an
    ``instance`` too takes nothing of another device there (#3234).

    It ends on ``close()``, when the object goes away, or on its client's
    ``stop()``, whichever comes first: ``__anext__`` raises
    ``StopAsyncIteration`` then and ever after, saying why, and the
    subscriptions no other watch holds are cancelled, the device's answers
    waited for up to 5 s; any not answered by then lapse with their
    lifetime. It holds the client only through its hub, which a stop shuts
    before it stops the client: a stop with live watches waits for their
    cancels, all at once, up to 5 s for a device that doesn't answer, and
    up to 2 s more for the hubs to let go of the client. A client started
    again doesn't revive it: watch again. A client runs at most 256 hubs
    at once, one for each set of watch settings in use (each with a range
    of subscriber process identifiers of its own): a watch of a 257th
    raises ``RuntimeError`` until one ends. Frozen; compares by identity
    and refuses ``copy`` and ``pickle``."""

    @property
    def address(self) -> str:
        """Where the device answered when the watch was made, as text
        ``BACnetClient.device`` reads back. A watch of a handle made from an
        address keeps every point there; one of a handle made from an
        instance follows the device, and each update's ``address`` says
        where it answers now."""
        ...

    @property
    def follows(self) -> bool:
        """True when the watch follows its device's instance from address
        to address (a handle made from an instance), False when it watches
        one address."""
        ...

    @property
    def instance(self) -> Optional[int]:
        """The instance the watch takes values of only: the one it was
        given for its address, or the one it follows. None for a watch of
        an address alone."""
        ...

    @property
    def points(self) -> tuple[tuple[ObjectIdentifier, PropertyIdentifier, Optional[int]], ...]:
        """The points watched, in the order named, added ones last, each
        once, as ``(object, property, array_index)``: Present_Value for a
        point named by its object alone."""
        ...

    @property
    def lifetime_ms(self) -> int:
        """Each subscription's lifetime, in milliseconds (whole seconds)."""
        ...

    @property
    def poll_interval_ms(self) -> int:
        """The time from the start of one poll of the device to the start
        of the next, in milliseconds."""
        ...

    @property
    def subscribe(self) -> bool:
        """Whether points are subscribed for COV where the device takes
        it; False polls every point."""
        ...

    def add(
        self,
        points: Iterable[
            str
            | ObjectIdentifier
            | tuple[ObjectIdentifier | str, PropertyIdentifier | str]
            | tuple[ObjectIdentifier | str, PropertyIdentifier | str, int]
        ],
    ) -> Awaitable[int]:
        """Watch ``points`` too, of the watch's device (at its address, or
        following it, as the watch does), each in what ``read_many`` takes;
        those watched already are left as they are.
        Resolves to the count newly watched. Each new point is read, then
        subscribed (or polled) under the watch's settings; one another
        watch of the same settings holds joins its subscription. Raised:
        ``TypeError`` or ``ValueError`` for a bad argument (one str, bytes
        or bytearray, no points, more than 4096, ALL, REQUIRED or OPTIONAL)
        before the awaitable is made; on await ``BacnetStateError``
        (``state`` ``"closed"``, also a ``RuntimeError``) once the watch has
        ended, or ``RuntimeError`` when the points would take the watch's hub
        past 4096 (nothing is added then)."""
        ...

    def remove(
        self,
        points: Iterable[
            str
            | ObjectIdentifier
            | tuple[ObjectIdentifier | str, PropertyIdentifier | str]
            | tuple[ObjectIdentifier | str, PropertyIdentifier | str, int]
        ],
    ) -> Awaitable[int]:
        """Stop watching ``points`` in this watch, each in what
        ``read_many`` takes. Done before this returns: no ``__anext__``
        begun after hands out one of them, an update already waiting
        included; one already waiting may still get an update it had
        taken. Resolves to the count removed. A point no other watch holds
        is cancelled on the wire afterwards, best effort, without delaying
        this. Raised: ``TypeError`` or ``ValueError`` for a bad argument,
        ``BacnetStateError`` (``state`` ``"closed"``, also a
        ``RuntimeError``) once the watch has ended."""
        ...

    def read_again(
        self,
        points: Optional[
            Iterable[
                str
                | ObjectIdentifier
                | tuple[ObjectIdentifier | str, PropertyIdentifier | str]
                | tuple[ObjectIdentifier | str, PropertyIdentifier | str, int]
            ]
        ] = None,
    ) -> Awaitable[int]:
        """Read ``points`` (every point when None) again now, each in what
        ``read_many`` takes; one the watch doesn't hold is passed over.
        Asked for before this returns. Resolves to the count of points to
        be read, without waiting for the reads. Each has an update when its
        read is answered, its value changed or not: a subscribed one with
        ``via`` ``"check"``, its subscription kept. The reads go as the
        watch's own do, in the device's turn and at the client's request
        rate, and calls made before a read goes share it. A silent device
        is probed at most every 10 s for calls, and its points are read
        once it answers. While another device answers for the watch's
        ``instance``, a call has it asked at most as often whether the right
        one is back; the points start again if it is, and have no update if
        not. Nothing is sent for a point that is ``"gone"``. Whether the
        device restarted is asked too: if so, its points are told
        (``WatchUpdate.restarted``) and subscribed again, also where
        another watch with other settings found it and this one, which only
        subscribes, didn't. A device that doesn't give its restart time in
        the same request is asked for it alone, once the wait since the last
        such read is over: 60 s at first, and longer while the time stays
        the same, up to the lifetime. But a device is asked once an hour,
        and no call has it asked sooner, if it answered the time with an
        error, if it fails a request that has the time in it or finds it too
        large, but answers the same without it, or if it left two requests
        for the time in a row unanswered, whether they had other values in
        them or not. One that had is enough if the device never gave the
        time with other values. Raised: ``TypeError`` or
        ``ValueError`` for a bad argument, ``BacnetStateError`` (``state``
        ``"closed"``, also a ``RuntimeError``) once the watch has ended."""
        ...

    @property
    def folded(self) -> int:
        """Changes folded into a later update of the same point because
        the watch hadn't handed the earlier one out yet, as of the last
        update handed out."""
        ...

    @property
    def closed(self) -> bool:
        """True once the watch has ended: closed, or its client stopped."""
        ...

    def close(self) -> Awaitable[None]:
        """End the watch: the iterator ends at once, then its subscriptions
        are cancelled. The await waits up to 5 s for the cancels; any the
        device hasn't answered by then lapse with their lifetime. A
        cancelled await leaves the cancels running. Closing again does
        nothing."""
        ...

    def __len__(self) -> int: ...
    def __aiter__(self) -> Watch: ...
    def __anext__(self) -> Awaitable[WatchUpdate]: ...
    def __aenter__(self) -> Awaitable[Watch]: ...
    def __aexit__(
        self,
        _exc_type: Optional[type[BaseException]] = None,
        _exc_val: Optional[BaseException] = None,
        _exc_tb: Optional[Any] = None,
    ) -> Awaitable[None]:
        """Close the watch, as ``close()``."""
        ...
    def __repr__(self) -> str: ...


@final
class WatchUpdate:
    """One change of a watched point, as a ``Watch`` hands it out (#2561):
    the point, its latest value, and how its watch goes. Frozen; refuses
    ``copy`` and ``pickle``, as the other read results do, and its
    ``Value`` copies and pickles.

    ``value`` and ``error`` together say where the value stands: ``value``
    alone is the value as last read or notified; both, a value read
    earlier while the latest read failed; ``error`` alone, no value yet or
    the device answers the property with an error; neither, no value
    yet."""

    @property
    def address(self) -> str:
        """Where the point is watched now, as text ``BACnetClient.device``
        reads back: the watch's address, or, for a watch that follows its
        device, where the device answers now."""
        ...

    @property
    def instance(self) -> Optional[int]:
        """The device's instance, when known: the one a following watch
        follows, else the one the device at the address named, or the
        discovery table's."""
        ...

    @property
    def moved(self) -> Optional[WatchMove]:
        """For a watch that follows its device: the latest move the watch
        took (it watches the point at ``moved.to``, which is ``address``,
        since ``moved.timestamp``); None before any move, and always for a
        watch of one address. A consumer that falls behind sees the latest
        move only: compare its ``count`` to tell a new one. The update a
        move makes is ``"starting"``, with the value read before; values
        from the new address follow."""
        ...

    @property
    def restarted(self) -> Optional[WatchRestart]:
        """The latest restart of the point's device that the watch found
        (#3233): what was commanded there may be lost. Each point of the
        device has an update that brings it, and it stays set in every later
        one: a ``count`` that differs from the last one seen for the point
        tells a new restart. A point that another watch with the same
        settings already holds has its last restart in the first update: the
        ``count`` to compare with, and news only for what was commanded
        before its ``timestamp``. None before any, and always from a device
        whose restarts can't be told."""
        ...

    @property
    def object_id(self) -> ObjectIdentifier:
        """The object."""
        ...

    @property
    def property_id(self) -> PropertyIdentifier:
        """The property whose value ``value`` is: Present_Value for a point
        named by its object alone."""
        ...

    @property
    def array_index(self) -> Optional[int]:
        """The array element watched, None for the whole property."""
        ...

    @property
    def state(
        self,
    ) -> Literal["starting", "subscribed", "polled", "unreachable", "gone", "other"]:
        """How the point's watch goes: ``"starting"`` (its first read and
        subscription haven't finished), ``"subscribed"`` (values come as
        COV notifications), ``"polled"`` (read with the device's other
        polled points; ``why`` says why), ``"unreachable"`` (the device
        stopped answering, and is asked again after a wait that grows to a
        minute: its subscribed points are then too, and ``"subscribed"``
        again, by the same subscription, once it answers or notifies; or it
        answers but not for this point,
        ``why.kind == "unanswered"``; or, for a watch that follows its
        device, another device answers at its address,
        ``why.kind == "replaced"``, while the watch looks for it)
        or ``"gone"`` (a watch of one address only: given up, nothing more
        is sent for it and nothing its address sends is taken as its own;
        ``why`` says whether the device moved or another device took its
        address). ``"other"`` for a state this version doesn't name. A
        device with none of its points polled is sent nothing between
        renewals, so a subscribed point shows its silence at the next one.
        ``"subscribed"`` and ``"polled"`` say that the last request was
        answered, not how old ``value`` is: compare ``timestamp`` with the
        poll interval."""
        ...

    @property
    def why(self) -> Optional[WatchReason]:
        """Why the point isn't subscribed, or, for a subscribed one, why it
        is unreachable; None while it is ``"subscribed"`` or
        ``"starting"``."""
        ...

    @property
    def note(self) -> Optional[str]:
        """Why the point is polled or not live, in words for a person to
        read; None when there is nothing to say. It can say more than
        ``why``, which is the one to act on: that the latest poll failed, or
        that a device behind a router isn't found while the client's
        discovery table is full (4,096 addresses)."""
        ...

    @property
    def value(self) -> Optional[Value]:
        """The value as last read or notified, its text naming the object's
        units or state; None before any. With ``error`` set too, it is a
        value read earlier while the latest read failed."""
        ...

    @property
    def error(self) -> Optional[BacnetError]:
        """Why the latest read gave no value, as the exception a typed read
        of the property would raise, never raised here: the device's error
        for the property or the object, or a ``BacnetError`` for an answer
        that left it out. None once a value was read or notified since."""
        ...

    @property
    def status_flags(self) -> Optional[Value]:
        """The object's Status_Flags as last read or notified with the
        value, a ``Value`` as an inventory's ``Point.status_flags`` is: its
        ``value`` a ``PropertyValue`` whose bit string names the set flags
        (``"IN_ALARM"``, ``"FAULT"``, ``"OVERRIDDEN"``,
        ``"OUT_OF_SERVICE"``); None before any."""
        ...

    @property
    def via(self) -> Optional[Literal["read", "cov", "poll", "check"]]:
        """How the value came: ``"read"`` (the watch's first read, or the
        read before a retried subscription), ``"cov"`` (a COV
        notification), ``"poll"`` or ``"check"`` (a read of a
        subscribed point: the first after its device was silent, one
        ``Watch.read_again`` asked for, or a check read, which the Rust
        watch settings can ask for); None before any value."""
        ...

    @property
    def timestamp(self) -> Optional[float]:
        """When the value came, as POSIX seconds by the wall clock, as
        ``time.time()``; None before any."""
        ...

    @property
    def cov_support(self) -> Literal["unknown", "not-offered", "offered", "accepted", "refused"]:
        """What is known of the point's COV subscription: ``"unknown"``,
        ``"not-offered"`` or ``"offered"`` (from the device's services,
        before it was asked), ``"accepted"`` or ``"refused"``."""
        ...

    @property
    def check_failures(self) -> int:
        """Reads of the subscribed point, ``Watch.read_again``'s or check
        reads, that gave no value, though the device is there: an update
        comes with each, and the point stays as it was. A silent device's
        points are ``"unreachable"`` instead."""
        ...

    def __repr__(self) -> str: ...


@final
class WatchReason:
    """Why a watched point isn't subscribed: polled, unreachable or given
    up (#2561). ``kind`` names it; the fields that kind carries are set,
    the others None; ``str()`` says it in a line. Frozen; refuses ``copy``
    and ``pickle``."""

    @property
    def kind(
        self,
    ) -> Literal[
        "refused",
        "poll-only",
        "no-answer",
        "unanswered",
        "full",
        "lapsed",
        "missing",
        "moved",
        "replaced",
        "foreign-sender",
        "unconfirmed",
        "other",
    ]:
        """The reason: ``"refused"`` (the device refused the subscription;
        not asked again), ``"poll-only"`` (the watch polls
        every point, ``subscribe=False``), ``"no-answer"`` (the first read or the
        subscription went unanswered; for a point still subscribed, its
        device is silent), ``"full"`` (the device's
        subscription table was full) or ``"lapsed"`` (a renewal failed),
        each subscribed again after a backoff; ``"unanswered"`` (the device
        answers, but not for this point, which is unreachable and asked for
        alone, less often the longer it lasts, until it answers);
        ``"missing"`` (no router to a remote device's network is known, nor
        ever was as the point was watched); ``"moved"`` (the device
        answers at ``to`` now) or ``"replaced"`` (device ``found`` answers
        at the address now, not ``watched``), either of which gives up a
        point of a watch of one address (a following watch is unreachable
        for ``"replaced"`` while it looks for its device, and follows a
        move; one of an address and an ``instance`` is unreachable for it
        until that device is back); ``"foreign-sender"`` (its notifications name device
        ``sender``, which can't be told from another device there, so it
        is polled, and by a watch of an address and an ``instance``
        subscribed again after a backoff); ``"unconfirmed"`` (a following watch's device doesn't
        name itself at its address when asked, so nothing it answers is
        taken; it is asked again later, no more than about an hour after
        its last answer, and the point starts once it does, at its new
        address if the device is found at another: watch a device that
        never does by its address; or, for a watch of an address and an
        ``instance``, the device there didn't say whether it is that one,
        and is asked again with the next poll). ``"other"`` for a reason this version
        doesn't name."""
        ...

    @property
    def error(self) -> Optional[str]:
        """The device's error, or the client's, as text, for
        ``"refused"``, ``"no-answer"``, ``"full"`` and ``"lapsed"``; else
        None."""
        ...

    @property
    def to(self) -> Optional[str]:
        """For ``"moved"``: where the device answers now, as text
        ``BACnetClient.device`` reads back; else None."""
        ...

    @property
    def watched(self) -> Optional[int]:
        """For ``"replaced"``: the instance the watch names, or else an
        earlier answer named for the point; else None."""
        ...

    @property
    def found(self) -> Optional[int]:
        """For ``"replaced"``: the instance the device at the address
        names itself by now, or None if it doesn't say which it is; else
        None."""
        ...

    @property
    def sender(self) -> Optional[int]:
        """For ``"foreign-sender"``: the instance the notifications name;
        else None."""
        ...

    def __str__(self) -> str: ...
    def __repr__(self) -> str: ...


@final
class WatchMove:
    """Where a followed device moved, as a watch took it (#2795): its own
    reads named the device at ``to``, and its old address no longer
    answered as it. Frozen; refuses ``copy`` and ``pickle``."""

    @property
    def from_(self) -> str:
        """Where the device answered before, as text ``BACnetClient.device``
        reads back. ``from_``, as ``from`` is a keyword."""
        ...

    @property
    def to(self) -> str:
        """Where it answers now, as text ``BACnetClient.device`` reads
        back."""
        ...

    @property
    def count(self) -> int:
        """How many moves the watch has taken for the point, this one
        included: compare it to tell a new move."""
        ...

    @property
    def timestamp(self) -> float:
        """When the watch took the move, as POSIX seconds by the wall
        clock, as ``time.time()``."""
        ...

    def __repr__(self) -> str: ...


@final
class WatchRestart:
    """A restart of a watched point's device, as the watch took it (#3233):
    the device's Time_Of_Device_Restart, which the watch read itself, isn't
    the one it read before. Frozen; refuses ``copy`` and ``pickle``.

    Not every restart is told. A device whose points are all subscribed isn't
    polled, and one that takes no ReadPropertyMultiple isn't asked by its
    polls: such a device is asked only after it announced itself or sent a
    restart notification, or after ``Watch.read_again``. So is one that
    doesn't say which device it is, in a watch without its ``instance``, and
    that up to an hour later. A device whose polls
    fit only without its restart time is asked for it once an hour, so its
    restarts are told up to an hour late, and two in that hour as one. A
    device without that property, or without a clock that moves, tells of
    none. One whose restart time moves by itself, as it works it out anew for
    each answer, is taken to have restarted at the first four such changes,
    and tells of nothing after them until the time stays the same. A device
    that corrects its restart time once its clock was set tells of one too
    many."""

    @property
    def count(self) -> int:
        """How many restarts the watch has taken for the point, this one
        included: one that differs from the last one seen tells a new
        restart."""
        ...

    @property
    def timestamp(self) -> float:
        """When the watch learnt of it, as POSIX seconds by the wall clock,
        as ``time.time()``."""
        ...

    @property
    def told_by(self) -> Literal["poll", "i-am", "restart-notification", "other"]:
        """What made the watch look: ``"poll"`` (nothing but the watch
        itself: a poll, a read that ``Watch.read_again`` asked for, or one
        that goes by itself later), ``"i-am"`` (the device announced
        itself) or ``"restart-notification"``. An announcement alone is no
        restart, as any station can send one. ``"other"`` for one this
        version doesn't name."""
        ...

    @property
    def at(self) -> BACnetTimeStamp:
        """When the device restarted, as it says itself: by its own clock,
        which may be wrong, or as a sequence number."""
        ...

    def __repr__(self) -> str: ...


@final
class Discovered:
    """One device that answered a ``BACnetClient.discover()`` (#2561). A
    ``BACnetClient.device()`` target, which pins the handle to ``address``.
    Refuses ``copy`` and ``pickle``."""

    @property
    def address(self) -> str:
        """Where the device answers, as text ``device()`` reads back:
        ``"192.168.1.10:47808"``, ``"mstp:5"``, ``"bip6:0x0004D2"``, an SC
        VMAC in hex, or a routed station as ``"2:0x05"``."""
        ...

    @property
    def network(self) -> int:
        """The network it is on: 0 for this client's own, else the number
        of the remote network a router passed its answer on from."""
        ...

    @property
    def instance(self) -> int:
        """Its Device instance."""
        ...

    @property
    def duplicate(self) -> bool:
        """True when another address claims the same instance: name this
        one by its address, or by this row, never by the instance."""
        ...

    @property
    def entry(self) -> DiscoveredDevice:
        """Its row in the discovery table: the largest APDU it takes, its
        segmentation support and its vendor."""
        ...

    def __repr__(self) -> str: ...


@final
class PriorityView:
    """An object's commands as read: its Priority_Array's sixteen slots,
    the slot in control, Relinquish_Default and Present_Value
    (``Device.priority_array`` and ``Device.relinquish``, #2561). Refuses ``copy`` and ``pickle``; its values
    copy and pickle."""

    @property
    def object_id(self) -> ObjectIdentifier:
        """The object read."""
        ...

    @property
    def slots(self) -> tuple[Optional[Value], ...]:
        """The sixteen slots, priority 1 first (``slots[7]`` is priority 8):
        each a ``Value``, or None for an empty slot."""
        ...

    @property
    def in_control(self) -> Optional[int]:
        """The slot in control: the lowest-numbered priority holding a
        command. None when every slot is empty, so Present_Value follows
        Relinquish_Default."""
        ...

    @property
    def relinquish_default(self) -> Optional[Value]:
        """Relinquish_Default; None when the device gave none."""
        ...

    @property
    def present_value(self) -> Value:
        """Present_Value."""
        ...

    def slot(self, priority: int) -> Optional[Value]:
        """The command at ``priority`` (an int from 1 to 16), None when its
        slot is empty. Another int raises ValueError, a bool or a non-int
        TypeError."""
        ...

    def __repr__(self) -> str: ...


@final
class Written:
    """A write the device acknowledged, as it was sent (#2561): what
    ``Device.write`` returns, and a ``BacnetReadBackError``'s and a
    ``BacnetNoPriorityArrayError``'s ``written``. Refuses ``copy`` and
    ``pickle``."""

    @property
    def address(self) -> str:
        """The device's address the write went to: ``"ip:port"``,
        ``"mstp:N"``, a B/IPv6 VMAC (``"bip6:0x0004D2"``), or on BACnet/SC
        its VMAC in hex (``"02:00:00:00:00:04"``), or a routed station as
        ``"2:0x05"``: text ``BACnetClient.device`` reads back."""
        ...

    @property
    def object_id(self) -> ObjectIdentifier:
        """The object written."""
        ...

    @property
    def property_id(self) -> PropertyIdentifier:
        """The property written."""
        ...

    @property
    def array_index(self) -> Optional[int]:
        """The array index written, None for the whole property."""
        ...

    @property
    def value(self) -> Value:
        """The value as sent: NULL for a relinquish."""
        ...

    @property
    def priority(self) -> Optional[int]:
        """The priority sent: the one asked for, or 16 for a property the
        standard makes commandable when none was. None when none was sent:
        a property that isn't commandable, or one that may be, written
        without one (the device then takes it at 16 if it is)."""
        ...

    @property
    def commandable(self) -> Literal["always", "optional", "never"]:
        """Whether the property takes priorities, as its object type and
        identifier say with nothing read: ``"always"`` (an output's
        Present_Value), ``"optional"`` (a value object's, commandable only
        when the object has a Priority_Array) or ``"never"``."""
        ...

    def __repr__(self) -> str: ...


@final
class WritePreview:
    """What ``Device.write`` of the same arguments would do, read first and
    sent nowhere (``Device.preview_write``, #2561). Refuses ``copy`` and
    ``pickle``."""

    @property
    def address(self) -> str:
        """Where the read went, and the write would go, as
        ``Device.address`` writes it."""
        ...

    @property
    def object_id(self) -> ObjectIdentifier:
        """The object it would write."""
        ...

    @property
    def property_id(self) -> PropertyIdentifier:
        """The property it would write."""
        ...

    @property
    def array_index(self) -> Optional[int]:
        """The array index it would write, None for the whole property."""
        ...

    @property
    def value(self) -> Value:
        """The value as it would be sent."""
        ...

    @property
    def priority(self) -> Optional[int]:
        """The slot it would take: the priority asked for, or 16, on a
        property the read found commandable; None on one it found isn't."""
        ...

    @property
    def occupancy(self) -> Literal["empty", "held", "not-commandable", "unknown"]:
        """Who holds that slot now: ``"empty"``, ``"held"`` (the write
        replaces a command, without telling whoever sent it),
        ``"not-commandable"``, or ``"unknown"`` when the device wouldn't
        give its slots."""
        ...

    @property
    def before(self) -> Optional[Value]:
        """What the write replaces: the slot's command when one holds it,
        or the property's value for one that isn't commandable. None for an
        empty slot, or when the device refused the read."""
        ...

    @property
    def effect(self) -> Literal["changes", "unchanged", "not-present-value", "unknown"]:
        """What the write does to Present_Value: ``"changes"`` (see
        ``changes_from`` and ``changes_to``), ``"unchanged"`` (a stronger
        slot keeps control when ``held_by`` names one),
        ``"not-present-value"`` for a write to another property, or
        ``"unknown"``."""
        ...

    @property
    def changes_from(self) -> Optional[str]:
        """Present_Value's text now, when ``effect`` is ``"changes"``."""
        ...

    @property
    def changes_to(self) -> Optional[str]:
        """Present_Value's text after the write, when ``effect`` is
        ``"changes"``."""
        ...

    @property
    def held_by(self) -> Optional[int]:
        """The stronger priority that keeps control, when ``effect`` is
        ``"unchanged"`` because of one."""
        ...

    @property
    def priorities(self) -> Optional[PriorityView]:
        """The object's commands as read, for a commandable property."""
        ...

    @property
    def denied(self) -> Optional[BacnetWriteDeniedError]:
        """The ``BacnetWriteDeniedError`` that ``Device.write`` would
        raise, never raised here, when the client's write policy refuses
        the priority; else None."""
        ...

    def __repr__(self) -> str: ...


@final
class Device:
    """One device, as a ``BACnetClient`` reaches it: what ``await
    client.device(target)`` returns (#2561). Its methods are the high-level
    calls.

    Made from an address (``"192.168.1.10"``, ``"mstp:5"``, ``"2:0x05"``, a
    ``discover()`` row) it is pinned there. Made from an instance (``1234``,
    ``"2:1234"``) it follows the instance, from where a device confirmed it
    to the client's own question: when the device stops answering at its
    address and one other address claims the instance and answers as it,
    the handle moves there. Its calls go to the device one at a time.

    An object is an ``ObjectIdentifier`` or text (``"ai:1"``,
    ``"analog-input:1"``); a property a ``PropertyIdentifier`` or text
    (``"pv"``, ``"present-value"``, ``"priority-array[8]"``). A wrong type
    raises TypeError and text the grammar refuses ValueError, when the call
    is made.

    A handle belongs to its client and keeps nothing of it between calls,
    so a ``Device`` left alive never holds a ``stop()`` back. After the
    client's ``stop()`` a call raises RuntimeError, as any call on a stopped
    client does, and ``address`` and ``instance`` say what was last known.
    After the client starts again, the next call makes the handle again
    from what it was named by, and it works as before: an address at once,
    an instance by looking it up afresh, which raises ``BacnetLookupError``
    until the client has heard from the device again. Refuses ``copy`` and
    ``pickle``."""

    @property
    def address(self) -> str:
        """Where the device answers now, as text ``BACnetClient.device``
        reads back: a pinned handle's address, or where a following handle
        last reached its instance."""
        ...

    @property
    def instance(self) -> Optional[int]:
        """The device instance, when known: from discovery, the instance
        the handle follows, or an earlier ``summary()`` or
        ``resolve_instance()``. None for a handle made from an address
        nothing has named yet."""
        ...

    @property
    def follows(self) -> bool:
        """True when the handle follows its instance, False when it is
        pinned to its address."""
        ...

    def cov_support(self) -> Literal["unknown", "not-offered", "offered", "accepted", "refused"]:
        """What is known of the device's COV support, with nothing sent:
        ``"not-offered"`` or ``"offered"`` from the services ``summary()``
        read, ``"accepted"`` or ``"refused"`` from a subscription a watch
        made, else ``"unknown"``, as it is while the client is stopped."""
        ...

    def read(
        self,
        object: ObjectIdentifier | str,
        property: PropertyIdentifier | str | None = None,
        *,
        index: Optional[int] = None,
    ) -> Awaitable[Value]:
        """Read one property: one ReadProperty.

        ``property`` is Present_Value when left out, and ``index`` an array
        element (0 is an array's size). With no ``property``, ``object``
        may be both as text: ``"ai:1 pv"``. The text of the value names no
        units and no state: ``read_many`` with the object's units or state
        texts in the same call names them.

        On await, the device's refusal raises ``BacnetProtocolError``,
        ``BacnetRejectError`` or ``BacnetAbortError``; no answer
        ``BacnetTimeoutError`` (where ``read_property`` raises
        ``BacnetAbortError``, reason 10); a following handle whose device
        can't be placed any more ``BacnetLookupError``. ALL, REQUIRED and
        OPTIONAL raise ValueError: ``read_object`` reads those."""
        ...

    def read_many(
        self,
        properties: Iterable[
            str
            | ObjectIdentifier
            | tuple[ObjectIdentifier | str, PropertyIdentifier | str]
            | tuple[ObjectIdentifier | str, PropertyIdentifier | str, int]
        ],
    ) -> Awaitable[Readings]:
        """Read many properties of any of the device's objects, in batches
        of ReadPropertyMultiple (up to 16 objects and 32 properties each;
        ReadProperty each once the device has refused that), in the order
        asked for.

        Each item is text (``"ai:1 pv"``, ``"ai:1"``), an
        ``ObjectIdentifier`` (its Present_Value), or an ``(object,
        property)`` or ``(object, property, index)`` tuple of the forms
        ``read`` takes. A value's text names its object's units, and its
        state by the object's texts, when the same call reads them.

        A property the device refuses, or one of an object it doesn't
        have, never raises: its ``Reading.error`` is set and the rest
        stand. A device that stops answering part way ends the read with
        what was read, and ``Readings.stopped`` says so; so does a later
        request the client's own link fails (a route lost, a send
        refused). A read raises only when nothing could be read:
        ``properties`` as one str, bytes or bytearray, or a bad item,
        TypeError or ValueError when the call is made; on await a device
        that can't be placed ``BacnetLookupError``, and a link that fails
        the first request what a single read raises for it (a
        ``BacnetError``)."""
        ...

    def read_object(
        self,
        object: ObjectIdentifier | str,
        properties: Optional[Iterable[PropertyIdentifier | str]] = None,
    ) -> Awaitable[Readings]:
        """Read one object's properties in one ReadPropertyMultiple (or by
        ReadProperty each once the device has refused that): every property
        when ``properties`` is left out, else those listed, whole
        properties only (one str, bytes or bytearray raises TypeError when
        the call is made). A property the device refused has its
        ``Reading.error`` set. A device that stops answering raises
        ``BacnetTimeoutError`` and keeps nothing, since an object's rows go
        together: ``stopped`` is always None."""
        ...

    def write(
        self,
        object: ObjectIdentifier | str,
        property: PropertyIdentifier | str,
        value: str | int | float | PropertyValue,
        *,
        priority: Optional[int] = None,
        index: Optional[int] = None,
    ) -> Awaitable[Written]:
        """Write one property: one WriteProperty, acknowledged.

        ``value`` is text in the value grammar, read for the property's
        datatype (``"72.5"``, ``"active"``, ``'"a string"'`` in quotes,
        ``\\"``, ``\\\\`` and ``\\u{..}`` inside them as ``Value.text``
        shows a string and no other backslash, ``"72.5@8"`` with a
        priority), an int or a float (read as its
        text; a bool raises TypeError), or a typed ``PropertyValue``, sent
        as it is. The priority is ``priority``, or the one the text names,
        or both when they agree. A property the standard makes commandable
        (an output's Present_Value) goes at the priority given, or at 16;
        one that may be (a value object's) at the priority given, or with
        none; any other with none. ``Written.priority`` says what went.

        Raised with nothing sent: TypeError or ValueError when the call is
        made, for a wrong type, bad text or a priority outside 1 to 16; on
        await ValueError for a value the property's datatype refuses, two
        different priorities, a priority on a property that isn't
        commandable, NULL to a commandable Present_Value (use
        ``relinquish``) and any write to Priority_Array; and
        ``BacnetWriteDeniedError`` for a priority the client's
        ``write_policy`` refuses (1, 2, 5 and 6 unless allowed). Then the
        device's refusal raises the usual protocol, reject or abort error,
        and no answer ``BacnetTimeoutError``: the write may or may not have
        been applied, and is never sent again."""
        ...

    def preview_write(
        self,
        object: ObjectIdentifier | str,
        property: PropertyIdentifier | str,
        value: str | int | float | PropertyValue,
        *,
        priority: Optional[int] = None,
        index: Optional[int] = None,
    ) -> Awaitable[WritePreview]:
        """What ``write`` of the same arguments would do, read first and
        sent nowhere: the slot it takes and who holds it, whether a
        stronger slot keeps Present_Value where it is, and what
        Present_Value becomes. One request. It raises what ``write`` raises
        before sending, except for the write policy, which
        ``WritePreview.denied`` reports instead."""
        ...

    def relinquish(self, object: ObjectIdentifier | str, priority: int) -> Awaitable[PriorityView]:
        """Release a command: NULL written to ``object``'s Present_Value at
        ``priority``, so the next slot down, or Relinquish_Default, takes
        over; then the object's priorities as read just after. One
        WriteProperty, then one ReadPropertyMultiple, or a ReadProperty of
        each of the three properties when the device refuses that.

        ``priority`` is required and is an int from 1 to 16: a bool, a
        float or anything else raises ``TypeError``, and another int
        ``ValueError``, when the call is made. On await, with nothing sent:
        an object type with no Priority_Array (an input, or a Channel)
        raises ``ValueError``, and a priority the client's ``write_policy``
        refuses (1, 2, 5 and 6 by default) ``BacnetWriteDeniedError``. Then
        the device's refusal of the write raises the usual protocol, reject
        or abort error, and no answer ``BacnetTimeoutError``. A relinquish
        the device acknowledged whose read after it failed raises
        ``BacnetReadBackError``, and one whose read says the object has no
        Priority_Array ``BacnetNoPriorityArrayError``; both say what was
        written (``written``), which needs no second send."""
        ...

    def priority_array(self, object: ObjectIdentifier | str) -> Awaitable[PriorityView]:
        """Read ``object``'s commands: its Priority_Array,
        Relinquish_Default and Present_Value in one ReadPropertyMultiple (a
        ReadProperty of each when the device refuses that). An object type
        with no Priority_Array raises ``ValueError`` on await with nothing
        sent; a device that says the object has none
        ``BacnetNoPriorityArrayError``; no answer ``BacnetTimeoutError``."""
        ...

    def objects(self) -> Awaitable[ObjectList]:
        """The device's Object_List: whole, or an element at a time when
        the device can't send it in one answer."""
        ...

    def summary(self) -> Awaitable[DeviceSummary]:
        """The device's summary: its name, vendor, model, firmware,
        protocol revision and what it supports, in one request. A handle
        that doesn't know its instance reads that first."""
        ...

    def inventory(
        self,
        *,
        types: Optional[Iterable[ObjectType | str]] = None,
        values: bool = False,
        settings: bool = False,
        details: bool = False,
    ) -> Awaitable[Inventory]:
        """The device's objects as point records, as an ``Inventory``: the
        device's summary, its Object_List, then the objects of ``types``
        (all by default; ``ObjectType`` or text such as ``"ai"``) in
        batches of ReadPropertyMultiple, up to 16 objects or 32 properties
        a request (ReadProperty each once the device has refused that).
        Each ``Point`` holds the object's name, description, units or state
        texts and whether it takes commands; ``values`` adds its
        Present_Value, Status_Flags, Event_State, Reliability and priority
        in control, ``settings`` its COV_Increment, range,
        Relinquish_Default and Polarity, ``details`` its Device_Type and
        Profile_Name.

        The whole read is one call: it holds the client throughout, so a
        ``stop()`` waits for it, and nothing comes back until every object
        is read. For a large device, ``points`` hands the same records out
        a batch at a time.

        A property the device can't give is a problem on its record, never
        raised. A device that goes silent while its objects are read ends
        the read with the records read so far: ``Inventory.stopped`` says
        why and ``Inventory.unread`` lists the rest. Raised: TypeError or
        ValueError for a bad argument when the call is made (``types`` as
        one str, an empty ``types``, a flag that isn't a bool); on await
        ``BacnetLookupError`` for a device that can't be placed, and what a
        single read raises for a device that doesn't answer the summary or
        the Object_List, or refuses the list (a list read element by
        element that fails at one element names it)."""
        ...

    def points(
        self,
        objects: Optional[Iterable[ObjectIdentifier | str]] = None,
        *,
        types: Optional[Iterable[ObjectType | str]] = None,
        values: bool = False,
        settings: bool = False,
        details: bool = False,
    ) -> Awaitable[PointIterator]:
        """The device's points as an async iterator, read as they are
        iterated: a ``PointIterator`` of the ``Point`` records ``inventory``
        reads, for a large device or a screen that fills as it goes. The
        await reads the Object_List (whole, or element by element) and
        keeps the objects of ``types``, each once; with ``objects`` it takes
        those of ``types``, each once, in order, and reads nothing.
        Iterating reads the next batch of objects whenever the last batch's
        points are out, one ReadPropertyMultiple while the device takes
        them: a large device's first points come at once, and an ``async
        for`` broken off reads no more. Each batch holds the client for its
        read alone; ``inventory`` reads the whole device in one call.

        A device that stops answering raises from ``__anext__`` (a
        ``BacnetTimeoutError``, say) once the points read before it are
        out; iterating again tries the first object not read again. A
        cancelled ``__anext__`` stops its request, and the next reads that
        batch again: no point is lost or repeated. After the client's
        ``stop()``, the points already read come out first, then
        ``__anext__`` raises ``RuntimeError``. Raised: TypeError or
        ValueError for a bad argument when the call is made; on await what
        ``inventory`` raises for the Object_List."""
        ...

    def watch(
        self,
        points: Iterable[
            str
            | ObjectIdentifier
            | tuple[ObjectIdentifier | str, PropertyIdentifier | str]
            | tuple[ObjectIdentifier | str, PropertyIdentifier | str, int]
        ],
        *,
        instance: Optional[int] = None,
        lifetime_ms: Optional[int] = None,
        poll_interval_ms: Optional[int] = None,
        subscribe: Optional[bool] = None,
    ) -> Awaitable[Watch]:
        """Watch ``points`` of the device, as a ``Watch``: an async
        iterator of ``WatchUpdate``s, each point's latest value and how its
        watch goes.

        Each item of ``points`` is what ``read_many`` takes: text
        (``"ai:1"``, ``"ao:2 priority-array[8]"``), an ``ObjectIdentifier``
        (its Present_Value), or an ``(object, property)`` or ``(object,
        property, index)`` tuple; each point once. A Present_Value is
        watched by SubscribeCOV on its object, any other property or element
        by SubscribeCOVProperty. Each point is read once, then subscribed
        for ``lifetime_ms`` at a time (1000 to 28800000 ms, whole seconds),
        renewed before each lifetime ends; a point the device won't
        subscribe, or every point with ``subscribe=False``, is polled, with
        the device's other polled points, every ``poll_interval_ms`` (1000
        to 3600000 ms). Both are ints of milliseconds, checked as the
        client's ``watch_lifetime_ms`` and ``watch_poll_interval_ms`` are
        (#2930). Devices behind one router take turns, one request at a
        time, so while the points of many devices there start, a poll there
        comes later: where that matters, watch a few devices at a time
        (#3241). A
        keyword left None takes the client's (``watch_lifetime_ms``,
        ``watch_poll_interval_ms``, ``watch_subscribe``); watches with equal
        settings share their subscriptions (#2603).

        A handle made from an instance (``follows``) watches its device
        wherever it answers (#2795): once the watch's own reads find the
        device at another address and its old one no longer answering as
        it, the points move there, each update saying so (``moved``, a
        ``WatchMove``) and where it is watched (``address``); while another
        device answers at its address the points are ``"unreachable"``
        (``why.kind == "replaced"``), never taken for it. A handle made from
        an address watches that address: a device that moves away is
        reported (``"gone"``, ``why.kind == "moved"``), another device there
        too (``"replaced"``). An announcement alone moves nothing.

        With ``instance`` (0 to 4194302; ``device.instance``, say), a watch
        of a handle made from an address takes values from that device at
        the address only (#3234): every read asks for the proof too, the
        Object_Identifier of that instance's own Device object, and a value
        without it is dropped. Without ``instance``, the device there when
        the watch starts is the one watched, whichever it is. While another
        device answers there every point is ``"unreachable"`` (``why.kind ==
        "replaced"``) and has no value, and goes on by itself once the device
        is back, asked for after the poll interval, then less often, up to a
        minute apart; it is never ``"gone"``. The proof costs no request where
        the device takes ReadPropertyMultiple, else two a poll. A watch of
        the address with ``instance`` and one without share no subscription.

        The watch runs on its own until it ends: ``close()`` (or leaving
        ``async with``), the object going away, or the client's ``stop()``.
        Its iterator then raises ``StopAsyncIteration``, and its
        subscriptions are cancelled, waiting up to 5 s for the device's
        answers. Raised: TypeError or ValueError for a bad argument when
        the call is made (one str, no points, more than 4096, ALL, REQUIRED
        or OPTIONAL, a ``lifetime_ms`` that isn't 1000 to 28800000 in
        whole seconds, a ``poll_interval_ms`` outside 1000 to 3600000, an
        ``instance`` that isn't 0 to 4194302 (every device answers for
        4194303), or any for a handle that follows its own; anything but an int for
        the three, and anything but a bool for ``subscribe``); on await what any call raises on a stopped client,
        and ``BacnetLookupError`` for a following handle whose device can't
        be placed, and ``RuntimeError`` when the client already runs
        watches of 256 different settings. Nothing is sent until the watch
        starts. Each renewal leaves room for two requests with every retry
        on the client's own timers (its ``apdu_timeout_ms``; for a client
        from ``endpoint.client()``, the endpoint's ``apdu_timeout_ms`` and
        ``apdu_retries``)."""
        ...

    def resolve_instance(self) -> Awaitable[int]:
        """The device instance: as known (``instance``), or from one read
        of the Device object by the wildcard instance, remembered
        afterwards."""
        ...

    def moved_to(self) -> Awaitable[Optional[str]]:
        """For a pinned handle whose instance is known: the one other
        address its instance is heard at now, while its own has gone quiet,
        as text ``BACnetClient.device`` reads back; else None. Always None
        for a following handle, which moves itself. Sends nothing."""
        ...

    def sc_port(self, port: ObjectIdentifier | str) -> Awaitable[ScPortFiles]:
        """Read ``port``, a Network Port, for its certificates (#2852): that
        it is a BACnet/SC port of protocol revision 24 or later, and the
        File each certificate is in, as an ``ScPortFiles``. One
        ReadPropertyMultiple, or ReadProperty each once the device has
        refused that.

        On await: ``BacnetNotScPortError`` for another object type (nothing
        sent) or network type, ``BacnetNoCertificateFilesError`` when the
        port names no File for a certificate, and the device's refusal or
        silence as for a read. An Abort that ended the read of a certificate
        File's reference raises ``BacnetAbortError``, not
        ``BacnetNoCertificateFilesError``: it isn't the port's answer."""
        ...

    def stage_sc_certificate(
        self,
        files: ScPortFiles,
        slot: Literal["operational", "issuer-1", "issuer-2"],
        pem: bytes | str,
    ) -> Awaitable[ScStagedCertificate]:
        """Put ``pem``, one PEM certificate, in ``slot`` of the port
        ``files`` names (#2852), as an ``ScStagedCertificate``. It waits on
        the port until an activation (``activate_changes``).

        Checked first, with nothing sent: a wrong type raises TypeError; a
        slot name, or a certificate the slot doesn't take (not one PEM
        CERTIFICATE block of at most 64 KiB the TLS library reads, a CA's
        certificate for ``"operational"``, or not a CA's for an issuer
        slot), ValueError, when the call is made. Then two requests to the
        slot's File: File_Size 0, and the certificate from its start.

        On await, with nothing sent: ``BacnetOtherDeviceError`` when
        ``files`` was read at another address than the handle sends to now,
        and ``BacnetCertificateUnsendableError`` when the certificate's
        write could not go (too long for a device that takes no segments,
        say). The device's Error or Reject to File_Size 0 raises as a
        write's, the File as it was; to the certificate's write, or when
        that never went, as another device claimed the instance in between,
        ``BacnetFileEmptiedError``, the File empty. Any other end of either
        write (no answer, an Abort, a failure as it was sent) raises
        ``BacnetFileMayBeEmptyError``, whose ``emptied`` says whether
        File_Size 0 was confirmed: stage the certificate again.

        A cancelled call (a task's ``cancel()``, or ``asyncio.wait_for``
        running out) raises CancelledError or TimeoutError in place of these,
        and the requests it sent may still take effect: what the File holds
        is not known, emptied perhaps. Read the port with ``sc_port`` (its
        ``changes_pending``) and stage the certificate again."""
        ...

    def validate_sc_port(self, port: ObjectIdentifier | str) -> Awaitable[ScPortValidation]:
        """Have the device judge the changes waiting on ``port``, a
        BACnet/SC Network Port (#2852), as an ``ScPortValidation``:
        VALIDATE_CHANGES written to its Command, which changes nothing, then
        its Command_Validation_Result read, the verdict.

        On await: ``BacnetNotScPortError`` for another object type, nothing
        sent; the device's refusal of the write, or no answer, as a
        write's; then ``BacnetVerdictUnreadError`` when the device took the
        Command and the verdict's read failed (its ``__cause__``). A
        cancelled call may have had its Command taken, which changes nothing
        but the verdict: validate again."""
        ...

    def activate_changes(self, *, password: Optional[str] = None) -> Awaitable[str]:
        """Have the device put the changes waiting on its ports in force
        (#2852): one ReinitializeDevice ACTIVATE_CHANGES, with ``password``
        when the device asks for one. Returns the address it went to. A
        BACnet/SC port then drops its connections and connects again under
        what it runs now, so a client that reaches the device through it
        loses the device until then, or for good when the new set doesn't
        fit its hub. Nothing here undoes it.

        An empty ``password``, or one longer than 20 characters, raises
        ValueError when the call is made, and one that is not a str
        TypeError. On await, the device's refusal or no answer raises as a
        write's: with no answer the activation may or may not have run. A
        cancelled call (a task's ``cancel()``, or ``asyncio.wait_for``
        running out) may have started the activation: wait for the device to
        come back, then read the port with ``sc_port``, whose
        ``changes_pending`` is False once the changes went into effect.

        The password is in no message and no ``repr``, and stored on no
        object. The binding checks it on your str and makes no copy of a
        refused one (a UTF-8 form CPython may cache inside the str stays
        with that object, which is yours). It clears its one copy of an
        accepted password when the call's Future ends; the copies made while
        the request is encoded and awaits its answer are ordinary memory,
        not cleared."""
        ...

    def __repr__(self) -> str: ...


@final
class ScPortFiles:
    """A BACnet/SC port on another device, as ``Device.sc_port`` read it
    (#2852): the File each of its certificates is in, as the device names
    them. What ``Device.stage_sc_certificate`` takes. Refuses ``copy`` and
    ``pickle``."""

    @property
    def address(self) -> str:
        """Where the device answered the read, as text
        ``BACnetClient.device`` reads back."""
        ...
    @property
    def port(self) -> ObjectIdentifier: ...
    @property
    def certificates(self) -> tuple[ObjectIdentifier, ObjectIdentifier, ObjectIdentifier]:
        """The File of each slot: operational, issuer-1, issuer-2."""
        ...
    def file(self, slot: Literal["operational", "issuer-1", "issuer-2"]) -> ObjectIdentifier:
        """The File of ``slot``."""
        ...
    @property
    def signing_request(self) -> Optional[ObjectIdentifier]:
        """The File the port's certificate signing request is in, when it
        names one."""
        ...
    @property
    def changes_pending(self) -> Optional[bool]:
        """Whether changes wait on the port, when it said; else None."""
        ...
    def __repr__(self) -> str: ...

@final
class ScStagedCertificate:
    """A certificate the device took into one of its port's Files, as
    ``Device.stage_sc_certificate`` returns it (#2852). It waits on the
    port until an activation. Refuses ``copy`` and ``pickle``."""

    @property
    def address(self) -> str: ...
    @property
    def port(self) -> ObjectIdentifier: ...
    @property
    def slot(self) -> Literal["operational", "issuer-1", "issuer-2"]: ...
    @property
    def file(self) -> ObjectIdentifier: ...
    @property
    def sha256(self) -> bytes:
        """The certificate's SHA-256 fingerprint, the digest of its DER, as
        ``ScInspectedCertificate.sha256`` gives it."""
        ...
    @property
    def octets(self) -> int:
        """How many octets of PEM text went."""
        ...
    def __repr__(self) -> str: ...

@final
class ScPortValidation:
    """What a device said of the changes waiting on a BACnet/SC port, as
    ``Device.validate_sc_port`` returns it (#2852). Refuses ``copy`` and
    ``pickle``."""

    @property
    def address(self) -> str: ...
    @property
    def port(self) -> ObjectIdentifier: ...
    @property
    def verdict(self) -> ScPortVerdict:
        """The port's Command_Validation_Result after the
        VALIDATE_CHANGES."""
        ...
    def __repr__(self) -> str: ...

@final
class ScPortVerdict:
    """A BACnet/SC port's Command_Validation_Result (#2852): whether the
    changes waiting on the port passed the device's checks, and why not.
    ``str()`` reads it as words: ``passed: ...`` or ``failed: ...`` with
    the value as a read shows it, or ``undecoded: `` and the octets in hex.
    What ``Device.validate_sc_port`` and ``BACnetServer.validate_sc_port``
    give. Refuses ``copy`` and ``pickle``."""

    @property
    def passed(self) -> bool:
        """Whether the changes passed: the result is OBJECT / SUCCESS."""
        ...
    @property
    def health(self) -> Optional[Health]:
        """The value; None when it isn't one BACnetHealth."""
        ...
    @property
    def octets(self) -> Optional[bytes]:
        """The octets as read, only when they don't hold one BACnetHealth;
        else None."""
        ...
    def __str__(self) -> str: ...
    def __repr__(self) -> str: ...

@final
class WritePolicy:
    """Which command priorities a ``BACnetClient``'s ``relinquish`` may use,
    given with its ``write_policy=`` keyword (#2561).

    ``WritePolicy()`` refuses 1 and 2 (life safety, Table 19-1), 5
    (critical equipment) and 6 (minimum on and off times, Clause 19.2.3):
    the four a program should not reach by accident. ``allow_priorities``
    gives a policy that allows some of them as well. The check costs no
    traffic: a refused call raises ``BacnetWriteDeniedError`` and sends
    nothing. ``write_property`` and the other typed calls don't look at
    it. Frozen (the class too: ``GUARDED`` can't be reassigned), equal to
    another policy refusing the same priorities, and hashable.

    Usage::

        policy = WritePolicy().allow_priorities([1])
        async with BACnetClient(write_policy=policy) as client:
            await client.relinquish("192.168.1.100:47808", oid, 1)
    """

    GUARDED: tuple[int, ...]
    """The priorities the default refuses: ``(1, 2, 5, 6)``."""

    def __new__(cls) -> WritePolicy:
        """The default policy, refusing ``GUARDED``."""
        ...

    def allow_priorities(self, priorities: Iterable[int]) -> WritePolicy:
        """The same policy, allowing ``priorities`` (ints from 1 to 16) as
        well; this one is unchanged. One that isn't an int raises TypeError,
        a bool included, and an int outside 1 to 16 ValueError."""
        ...

    def allows(self, priority: int) -> bool:
        """Whether a relinquish at ``priority`` may go."""
        ...

    @property
    def refused(self) -> tuple[int, ...]:
        """The priorities refused, 1 first."""
        ...

    def __eq__(self, other: object, /) -> bool: ...
    def __hash__(self) -> int: ...
    def __repr__(self) -> str: ...


@final
class CovNotification:
    """A Change-of-Value notification about one object received from a remote
    device: a ConfirmedCOVNotification or UnconfirmedCOVNotification, which
    ``subscribe_cov`` and ``subscribe_cov_property`` subscriptions bring."""

    @property
    def kind(self) -> Literal["object"]:
        """``"object"``; a ``CovNotificationMultiple`` reads ``"multiple"``."""
        ...

    @property
    def subscriber_process_identifier(self) -> int: ...

    @property
    def initiating_device_identifier(self) -> ObjectIdentifier: ...

    @property
    def monitored_object_identifier(self) -> ObjectIdentifier: ...

    @property
    def time_remaining(self) -> int: ...

    @property
    def delivery(self) -> str: ...

    @property
    def source_mac(self) -> bytes: ...

    @property
    def source_network(self) -> Optional[int]: ...

    @property
    def source_address(self) -> Optional[bytes]: ...

    @property
    def values(self) -> Any:
        """List of property value change entries: dicts with ``property_id``,
        ``array_index`` and ``value``. ``value`` is a ``PropertyValue`` shaped
        as a read result is, or ``bytes`` when the octets' framing is broken."""
        ...

    def __repr__(self) -> str: ...


@final
class CovNotificationMultiple:
    """A Change-of-Value notification about several objects received from a
    remote device: a ConfirmedCOVNotificationMultiple or
    UnconfirmedCOVNotificationMultiple, which ``subscribe_cov_property_multiple``
    subscriptions bring (#2654). It arrives on ``cov_notifications()`` beside
    ``CovNotification`` objects, in the order they came."""

    @property
    def kind(self) -> Literal["multiple"]:
        """``"multiple"``; a ``CovNotification`` reads ``"object"``."""
        ...

    @property
    def subscriber_process_identifier(self) -> int: ...

    @property
    def initiating_device_identifier(self) -> ObjectIdentifier: ...

    @property
    def time_remaining(self) -> int: ...

    @property
    def timestamp(
        self,
    ) -> Optional[tuple[tuple[int, int, int, int], tuple[int, int, int, int]]]:
        """When the last change the notification conveys happened, as
        ``((year, month, day, day_of_week), (hour, minute, second,
        hundredths))``, the year in full; ``None`` when no value carries a
        time of change."""
        ...

    @property
    def delivery(self) -> str: ...

    @property
    def source_mac(self) -> bytes: ...

    @property
    def source_network(self) -> Optional[int]: ...

    @property
    def source_address(self) -> Optional[bytes]: ...

    @property
    def objects(self) -> Any:
        """The objects reported, in order: dicts with
        ``monitored_object_identifier`` and ``values``. Each value is a dict
        with ``property_id``, ``array_index``, ``value`` (as in
        ``CovNotification.values``) and ``time_of_change``, an ``(hour,
        minute, second, hundredths)`` tuple, or ``None`` when the
        subscription didn't ask for timestamps. One property may appear more
        than once, a timestamped one changing several times."""
        ...

    def __repr__(self) -> str: ...


@final
class CovNotificationIterator:
    """Async iterator yielding ``CovNotification`` and
    ``CovNotificationMultiple`` objects, in the order they arrived; ``kind``
    tells them apart. One that falls behind
    the client's COV channel loses the oldest and adds them to ``missed``. A
    cancel that lands while a notification is being delivered, as a timed-out
    ``asyncio.wait_for`` does, puts it back: the next ``__anext__`` returns it
    first. Concurrent ``__anext__`` calls complete one at a time. Read it from
    one running event loop (``asyncio.run`` is fine): an item on its way to a
    read whose loop stops for good holds up later reads, which raise one
    ``RuntimeWarning`` after 5 s and keep waiting. Iteration ends when the
    client stops."""

    def __aiter__(self) -> CovNotificationIterator: ...
    def __anext__(self) -> Awaitable[CovNotification | CovNotificationMultiple]: ...
    @property
    def missed(self) -> int:
        """Notifications lost so far: because this iterator fell behind,
        or dropped on the way to a read, as when its event loop closed first."""
        ...


@final
class IHave:
    """An I-Have this client received (#1850), frozen."""

    @property
    def device_identifier(self) -> ObjectIdentifier: ...
    @property
    def object_identifier(self) -> ObjectIdentifier: ...
    @property
    def object_name(self) -> str: ...
    @property
    def source_mac(self) -> bytes:
        """The link-layer peer it came from: the device, or the router that
        passed it on."""
        ...
    @property
    def source_network(self) -> int | None:
        """SNET, when a router passed it on from another network."""
        ...
    @property
    def source_address(self) -> bytes | None:
        """SADR, when a router passed it on from another network."""
        ...


@final
class IHaveIterator:
    """Async iterator over every I-Have from one ``i_have_events()`` call. The
    client never waits for it: one more than 256 behind loses the oldest and
    adds them to ``missed``. A cancel that lands while an item is being
    delivered puts it back: the next ``__anext__`` returns it first.
    Concurrent ``__anext__`` calls complete one at a time. Read it from one
    running event loop (``asyncio.run`` is fine): an item on its way to a read
    whose loop stops for good holds up later reads, which raise one
    ``RuntimeWarning`` after 5 s and keep waiting. Iteration ends when the
    client stops."""

    def __aiter__(self) -> IHaveIterator: ...
    def __anext__(self) -> Awaitable[IHave]: ...
    @property
    def missed(self) -> int:
        """I-Haves lost so far: because this iterator fell behind, or dropped on the way to a read, as when its event loop closed first."""
        ...


@final
class DiscoveredRouter:
    """A router heard from during ``discover_routers()`` (#1850), frozen."""

    @property
    def mac(self) -> bytes:
        """The router's MAC on the local network: the next hop to ``networks``."""
        ...
    @property
    def networks(self) -> list[int]:
        """Every network it listed, ascending, each once."""
        ...


@final
class RoutingTableEntry:
    """One entry of a router's routing table (#2612), frozen. Refuses
    ``copy`` and ``pickle``."""

    @property
    def network(self) -> int:
        """The network the entry is for."""
        ...
    @property
    def port_id(self) -> int:
        """The router's identifier for the port that reaches ``network``."""
        ...
    @property
    def port_info(self) -> bytes:
        """The port information octets, which the standard defines only as an
        octet string (typically dial-up details for a point-to-point link);
        empty when the entry has none."""
        ...


@final
class RoutingTable:
    """A router's routing table, as ``BACnetClient.routing_table()`` read it
    (#2612), frozen. Refuses ``copy`` and ``pickle``."""

    @property
    def entries(self) -> list[RoutingTableEntry]:
        """The entries in the order the router listed them, across every
        acknowledgement. Empty for a router that answered with an empty
        table: a router that did not answer raises instead."""
        ...
    @property
    def acks(self) -> int:
        """How many acknowledgements carried the entries."""
        ...
    @property
    def truncated(self) -> bool:
        """Whether the call stopped at its ``total`` or ``max_entries`` bound,
        or lost acknowledgements, rather than after a quiet interval. It
        covers those cases only: a quiet end does not prove the table whole
        (on MS/TP, acknowledgements after the first wait for the router's
        token), so use a larger ``quiet`` on a slow trunk. A late
        acknowledgement of an earlier query to the same router can also be
        counted by the next one (nothing pairs answers with questions), so
        leave a gap between repeated queries; entries are reported as
        received, so a network number can appear twice."""
        ...


@final
class RoutedPathLimit:
    """One routed path, a router on the local link and a destination
    network, with the size limit the client holds for it, as
    ``BACnetClient.routed_path_limits()`` lists it (#2667), frozen. Its
    ``repr`` writes the router in the link's own form. Refuses ``copy`` and
    ``pickle``."""

    @property
    def router(self) -> bytes:
        """The router's MAC on the local link, as ``DiscoveredRouter.mac``
        gives it; the routed-path calls take it back."""
        ...
    @property
    def network(self) -> int:
        """The destination network."""
        ...
    @property
    def max_npdu(self) -> int:
        """The limit requests on the path are sized to, in NPDU octets: the
        configured limit (228 without one), lowered to the learned one."""
        ...
    @property
    def source(self) -> Literal["default", "configured", "learned"]:
        """Where ``max_npdu`` comes from: ``"default"`` (228 octets),
        ``"configured"``, or ``"learned"`` from a router's too-long reject
        when that is lower than the configured limit."""
        ...
    @property
    def configured_max_npdu(self) -> Optional[int]:
        """The limit set with ``configure_routed_path_max_npdu``, or None."""
        ...
    @property
    def learned_max_npdu(self) -> Optional[int]:
        """One octet under the smallest frame a router refused as too long on
        this path, or None; never below 228."""
        ...
    @property
    def below_minimum_reject_seen(self) -> bool:
        """Whether a too-long reject for a request of 228 NPDU octets or
        fewer was dropped on this path since its limit was last set or
        cleared: the sign of a router that carries less than every router
        must, whose requests end by timeout."""
        ...

    def __repr__(self) -> str: ...


@final
class NetworkReport:
    """A network-layer report this client received (#1850), frozen. Fields
    that don't apply to its ``kind`` are None."""

    @property
    def kind(self) -> Literal["i_am_router_to_network", "network_number_is",
                              "reject_message_to_network", "routing_table",
                              "other"]: ...
    @property
    def source_mac(self) -> bytes:
        """The link-layer peer that sent it: for an I-Am-Router-To-Network,
        the router to send through."""
        ...
    @property
    def source_network(self) -> int | None:
        """SNET, when a router passed it on from another network."""
        ...
    @property
    def source_address(self) -> bytes | None:
        """SADR, when a router passed it on from another network."""
        ...
    @property
    def networks(self) -> list[int] | None:
        """The networks an I-Am-Router-To-Network lists, in its order."""
        ...
    @property
    def network(self) -> int | None:
        """A Network-Number-Is's network, or the one a refused message was for."""
        ...
    @property
    def configured(self) -> bool | None:
        """Whether a Network-Number-Is sender had its number configured."""
        ...
    @property
    def entries(self) -> list[RoutingTableEntry] | None:
        """The entries one Initialize-Routing-Table-Ack lists, for the
        ``"routing_table"`` kind (#2612)."""
        ...
    @property
    def reason(self) -> int | None:
        """A Reject-Message-To-Network's reason octet."""
        ...


@final
class NetworkReportIterator:
    """Async iterator over the network reports from one ``network_reports()``
    call. The client never waits for it: one more than 64 behind loses the
    oldest and adds them to ``missed``. A cancel that lands while an item is
    being delivered puts it back: the next ``__anext__`` returns it first.
    Concurrent ``__anext__`` calls complete one at a time. Read it from one
    running event loop (``asyncio.run`` is fine): an item on its way to a read
    whose loop stops for good holds up later reads, which raise one
    ``RuntimeWarning`` after 5 s and keep waiting. Iteration ends when the
    client stops."""

    def __aiter__(self) -> NetworkReportIterator: ...
    def __anext__(self) -> Awaitable[NetworkReport]: ...
    @property
    def missed(self) -> int:
        """Reports lost so far: because this iterator fell behind, or dropped on the way to a read, as when its event loop closed first."""
        ...


# ---------------------------------------------------------------------------
# Exceptions
# ---------------------------------------------------------------------------

class BacnetError(Exception):
    """Base exception for all BACnet errors.

    Raised as itself for, among others, a device that acknowledged a request
    with the other kind of acknowledgement than its service takes: a
    Complex-ACK to a write or a Simple-ACK to a read (#2721). The request
    failed at once with no retry, and whether the device carried it out is
    unknown.
    """
    ...

@type_check_only
class ObjectPropertyReference(TypedDict):
    """The object, property and array index a structured error names."""
    object_identifier: ObjectIdentifier
    property_identifier: PropertyIdentifier
    property_array_index: int | None


class BacnetProtocolError(BacnetError):
    """Raised on BACnet protocol-level errors (Error PDU).

    Some services answer with a structured error body that adds fields to the
    class and code. Each such attribute is None unless the device's error
    carried it.

    Attributes:
        error_class: The BACnet error class, an ``ErrorClass`` member
            (an int equal to the wire value, #1816).
        error_code: The BACnet error code, an ``ErrorCode`` member.
        first_failed_element_number: For an AddListElement or
            RemoveListElement ChangeList-Error, or a CreateObject-Error, the
            position (from 1) of the list element or initial value that
            failed, or 0 when the request failed for another reason. A
            server's write_property_local of a list whose object refuses one
            element sets it to that element's position in the list written.
        first_failed_write_attempt: For a WritePropertyMultiple-Error, the
            object, property and index of the first write that failed.
        first_failed_subscription: For a SubscribeCOVPropertyMultiple-Error
            about one COV reference, its object, property and index. None for
            a general failure of the request.
        vendor_id: For a ConfirmedPrivateTransfer-Error, the vendor of the
            private service.
        service_number: For a ConfirmedPrivateTransfer-Error, the private
            service number.
        error_parameters: For a ConfirmedPrivateTransfer-Error, the encoded
            vendor-defined error parameters, when the device sent any.
        vt_session_identifiers: For a VT-Close error that lists them, the
            local identifiers of the VT sessions that could not be closed.
    """
    error_class: ErrorClass
    error_code: ErrorCode
    first_failed_element_number: Optional[int]
    first_failed_write_attempt: Optional[ObjectPropertyReference]
    first_failed_subscription: Optional[ObjectPropertyReference]
    vendor_id: Optional[int]
    service_number: Optional[int]
    error_parameters: Optional[bytes]
    vt_session_identifiers: Optional[list[int]]

class BacnetTimeoutError(BacnetError):
    """Raised when a BACnet operation times out.

    Attributes:
        busy_router: When a router on the way said it was busy for the
            device's network (its Reject-Message-To-Network gave reason 2)
            before the request timed out (#2724): that router's address in
            the link's own form, as ``BacnetNetworkRejectError.router``
            writes it. ``None`` otherwise.
        busy_network: The network that router was busy for, or ``None``.
    """
    busy_router: str | None
    busy_network: int | None

class BacnetRejectError(BacnetError):
    """Raised when a BACnet request is rejected.

    Attributes:
        reason: The reject reason, a ``RejectReason`` member (an int equal
            to the wire value, #1816).
    """
    reason: RejectReason

class BacnetAbortError(BacnetError):
    """Raised when a BACnet transaction is aborted.

    A typed call that runs out of retries raises it with ``reason``
    ``TSM_TIMEOUT``, the client's own abort.

    Attributes:
        reason: The abort reason, an ``AbortReason`` member (an int equal
            to the wire value, #1816).
        busy_router: For a ``TSM_TIMEOUT`` after a router on the way said
            it was busy for the device's network (its
            Reject-Message-To-Network gave reason 2, #2724): that router's
            address in the link's own form, as
            ``BacnetNetworkRejectError.router`` writes it. ``None``
            otherwise.
        busy_network: The network that router was busy for, or ``None``.
    """
    reason: AbortReason
    busy_router: str | None
    busy_network: int | None

class BacnetLogNotAdvancingError(BacnetError):
    """Raised when a paged log read can't advance (#1530).

    The device answered a page by sequence number with records from before
    the one asked for, as bacnet-stack 1.6.1 does past its sequence wrap, or
    with none where its record counts say it holds that record. Read the log
    by position instead.

    Attributes:
        requested: The sequence number asked for.
        returned: What the device numbered the first record it sent; None
            when it sent none.
    """
    requested: int
    returned: int | None

class BacnetReadRangeViolationError(BacnetError):
    """Raised when a strict ``read_range`` refuses an answer that breaks a
    ReadRange rule (#1531). Read again with ``validation="lenient"`` to keep
    the answer and the rules it broke.

    Attributes:
        rule: The rule broken, in snake case, such as
            ``"zero_first_sequence_number"``.
    """
    rule: str

class BacnetBvlcNakError(BacnetError):
    """Raised when a BBMD answers a management request (``read_bdt`` and
    its siblings, #1841) with a BVLC-Result NAK. No reply raises
    ``BacnetTimeoutError`` instead, so a refusal and silence never share a
    class.

    Attributes:
        result_code: The BVLC result code it sent, such as 0x0010 (Write-BDT
            refused), 0x0030 (registration refused) or 0x0050 (delete refused).
    """
    result_code: int

class BacnetBvlcUnexpectedResponseError(BacnetError):
    """Raised when a management request (``read_bdt`` and its siblings,
    #1841) is answered by a BVLC message it doesn't take, such as a success
    result to a table read.

    Attributes:
        expected: The BVLC function code the request takes as its answer.
        got: The BVLC function code that came.
    """
    expected: int
    got: int

class BacnetNetworkRejectError(BacnetError):
    """Raised when a router refuses a message the client sent, sending back
    a Reject-Message-To-Network: a confirmed request to a ``RoutedTarget``
    (#2724) or a ``routing_table()`` query (#2612). A request fails at once,
    with no retry, for reason 1 (no route to the network), 6 (an address
    length the router found invalid), 0 (other), 5 or a reason the standard
    doesn't define. A busy router (reason 2) leaves the request to its
    retries; if they run out, the timeout's ``busy_router`` and
    ``busy_network`` name it. The client takes a reject as a request's own
    only when the router it went through delivered it to this station alone
    (not as a broadcast), naming its network, after it was sent. Silence
    raises ``BacnetTimeoutError`` instead.

    Attributes:
        reason: The reject reason octet the router sent.
        network: The network the router named.
        router: The router's address in the link's own form, such as
            ``"10.0.0.1:47808"`` or ``"mstp:5"``, which a ``RoutedTarget``'s
            ``router`` takes; ``"0x"`` and hex, which no target takes, when
            the transport doesn't name its link or the MAC has another
            length than the link's (#2926); ``None`` for
            ``routing_table()``.
        reached_device: ``False`` when the reject was for the one frame the
            request had sent, so the device never received it. ``None``
            when the device may have it, and a write may have taken
            effect: once a retry or a segment went first, and when the
            reject may have been for an earlier request to that network
            (#3240) or another message the client sent there, such as the
            acknowledgment of a notification or an unconfirmed request
            (#3244), since a reject names no request. After a request to
            that network got no answer, the ones that follow each other to
            a router that refuses it all say ``None``. A client that takes
            confirmed notifications (COV or events) from behind that router
            acknowledges them all the time, so nearly every request refused
            there says ``None``: the reject may have been for an
            acknowledgment, so that is no fault. A ``watch()`` doesn't cause
            it, however many points it has. On an endpoint it is always
            ``None``: its server sends over the same link, and the reject
            may have been for one of its messages.
    """
    reason: int
    network: int
    router: str | None
    reached_device: bool | None

class BacnetLookupError(BacnetError, LookupError):
    """Raised when no device could be placed for the name a call gave
    (#2561): no address in the discovery table claims the instance and none
    answered a Who-Is for it, or no router is known for a routed address's
    network, which the message puts down to the discovery table when that was
    full and may have dropped its answer (#3248). Also a ``LookupError``.
    Nothing was sent to the device. The typed ``_from_device`` and
    ``_to_device`` calls raise it for an instance the table doesn't hold.
    ``client.device(instance)`` raises it when the one address claiming the
    instance, asked which device answers there, didn't answer as it (#2824);
    ``at`` is that address and ``answer`` says what it did. A write or
    relinquish through a handle made from an instance raises it when the
    device isn't taken for the instance at the address the handle holds
    (#2795): a write never goes to another address on its own. Read through
    the handle to have it look for the device, then write again.

    Attributes:
        target: The device as it was named: an instance (``"1234"``,
            ``"2:1234"``) or an address (``"2:0x05"``).
        instance: The instance named (``1234`` for ``"1234"`` or
            ``"2:1234"``); None when the device was named by an address.
        candidates: An empty list here.
        at: The address asked which device answers there, as ``(network,
            mac)`` (network 0 the local one): the instance's one claim, or
            the address a following handle holds; else None.
        candidate: As ``(network, mac)``, or None. For ``device()`` while
            handles already follow the instance at ``at``: the address
            whose device did confirm it; a new handle never moves the live
            ones, so read through them (a read asks their address and moves
            them) or drop them, then make the handle again. For a write
            through a following handle: the one other address the
            discovery table has the instance at, an unconfirmed hint, as
            the table takes I-Ams nobody asked for.
        answer: What the device at ``at`` did, asked which device it is:
            ``"silent"``, ``"another-device"`` (``answer_instance`` names
            it, also when it announced itself so while a write waited for
            its turn there), ``"no-device-object"``, ``"refused"`` or
            ``"failed"``; None when it wasn't asked (no route to it is
            known), or for another lookup error.
        answer_instance: The instance the device at ``at`` answered as, or
            announced, for ``"another-device"``; else None.
    """
    target: Optional[str]
    instance: Optional[int]
    candidates: list[tuple[int, bytes]]
    at: Optional[tuple[int, bytes]]
    candidate: Optional[tuple[int, bytes]]
    answer: Optional[str]
    answer_instance: Optional[int]

class BacnetAmbiguousDeviceError(BacnetLookupError):
    """Raised when a call names a device by its instance and two or more
    addresses in the discovery table claim that instance, so which device is
    meant is unknown (#2560). A ``BacnetLookupError``. Nothing was sent.
    Each claimant keeps its own entry in ``discovered_devices()`` and stays
    reachable by its address; once only one claims the instance, by the
    purge or a new I-Am, the instance works again.

    Attributes:
        target: The instance, as text.
        instance: The device instance the call named.
        candidates: Every claimant as ``(network, mac)``, ordered by network
            and then MAC: network 0 is the local network, where ``mac`` is
            the device's own; on another network it is the device's MAC
            there. Each is a ``BACnetClient.device()`` target.
    """
    instance: int
    candidates: list[tuple[int, bytes]]

class BacnetPagingError(BacnetError):
    """Raised when a device breaks a rule of a paged read, so reading on
    would repeat what was read or never end (#2561): an answer naming an
    object an earlier answer named, or saying more remain with no new
    object to go on after. No call of this release's Python API pages yet;
    the alarm reads to come raise it.

    Attributes:
        service: The paged service, such as ``"GetEventInformation"``.
        object_id: The object named again; None when none was.
    """
    service: str
    object_id: Optional[ObjectIdentifier]

class BacnetWriteDeniedError(BacnetError):
    """Raised when the client's ``write_policy`` refuses the priority a
    ``write`` or ``relinquish`` names (#2561): 1, 2, 5 or 6 by default.
    Nothing was sent. The message says how to allow it:
    ``BACnetClient(write_policy=WritePolicy().allow_priorities([n]))``.

    Attributes:
        priority: The priority refused, 1 to 16.
        relinquish: True for a relinquish.
        object_id: The object named.
        property_id: The property named (Present_Value for a relinquish).
        array_index: The array index named, None for the whole property.
    """
    priority: int
    relinquish: bool
    object_id: ObjectIdentifier
    property_id: PropertyIdentifier
    array_index: Optional[int]

class BacnetReadBackError(BacnetError):
    """Raised when the device acknowledged a ``relinquish``, so it took
    effect, but the read of the object's priorities after it failed
    (#2561). Don't send it again: read them with ``priority_array`` once the
    device answers. ``__cause__`` is why the read failed, such as a
    ``BacnetTimeoutError``; this class is not one, so a retry on timeouts
    leaves it alone.

    Attributes:
        written: The relinquish as the device acknowledged it.
    """
    written: Written

class BacnetNoPriorityArrayError(BacnetProtocolError):
    """Raised when the device says the object has no Priority_Array, so its
    Present_Value isn't commandable: a value object built without one
    (#2561). ``error_class`` and ``error_code`` are the device's PROPERTY
    and UNKNOWN_PROPERTY. After a ``relinquish``, the device took the NULL
    first as a write to a property that isn't commandable, which changes
    nothing, and ``written`` holds it.

    Attributes:
        object_id: The object.
        written: The relinquish acknowledged before the read; None for
            ``priority_array``, which writes nothing.
    """
    object_id: ObjectIdentifier
    written: Optional[Written]

class BacnetScPortError(BacnetError):
    """Raised by a step on a BACnet/SC port's certificates (#2852): the
    ``Device`` calls ``sc_port``, ``stage_sc_certificate`` and
    ``validate_sc_port``, and the application's own ``BACnetServer`` calls.
    Each subclass says by its class what was done, so a caller never reads
    the message. A step that failed after a request went has that
    request's exception as ``__cause__``; none of these classes is a
    ``BacnetTimeoutError``, even when the cause is, so a retry on timeouts
    leaves a stage that may have emptied a File alone."""

class BacnetNotScPortError(BacnetScPortError):
    """The object is not a BACnet/SC Network Port of protocol revision 24
    or later. Only the read went, or nothing for another object type.

    Attributes:
        port: The object named.
        network_type: Its Network_Type in kebab case (``"ipv4"``), for a
            Network Port; else None.
    """
    port: ObjectIdentifier
    network_type: Optional[str]

class BacnetNoCertificateFilesError(BacnetScPortError):
    """The port names no File for a certificate, as a device that claims
    revision 24 does.

    Attributes:
        port: The Network Port.
        property_id: The property that names none.
    """
    port: ObjectIdentifier
    property_id: PropertyIdentifier

class BacnetOtherDeviceError(BacnetScPortError):
    """Nothing was sent: the ``ScPortFiles`` given were read at another
    address than the handle sends to now. Read the port again.

    Attributes:
        read_at: Where the port was read, as ``Device.address`` gives it.
        sends_to: Where the handle sends now.
    """
    read_at: str
    sends_to: str

class BacnetCertificateUnsendableError(BacnetScPortError):
    """Nothing was sent: the certificate's write could not go, so neither
    request went and the File is as it was. ``__cause__`` says why.

    Attributes:
        slot: ``"operational"``, ``"issuer-1"`` or ``"issuer-2"``.
        file: The slot's File.
    """
    slot: Literal["operational", "issuer-1", "issuer-2"]
    file: ObjectIdentifier

class BacnetFileEmptiedError(BacnetScPortError):
    """The device took File_Size 0, then answered the certificate's write
    with its Error or Reject, or that write never went, as when another
    device claimed the instance in between or the device there announced
    itself as another one (the ``__cause__``): the File is empty, and stays
    so until a certificate is staged again.

    Attributes:
        slot: ``"operational"``, ``"issuer-1"`` or ``"issuer-2"``.
        file: The slot's File.
    """
    slot: Literal["operational", "issuer-1", "issuer-2"]
    file: ObjectIdentifier

class BacnetFileMayBeEmptyError(BacnetScPortError):
    """A write of the stage ended without the device's answer: no answer,
    an Abort, or a failure as it was sent (the ``__cause__``). Whether the
    device carried it out is not known, so stage the certificate again.

    Attributes:
        slot: ``"operational"``, ``"issuer-1"`` or ``"issuer-2"``.
        file: The slot's File.
        emptied: True when the device confirmed File_Size 0, so it is the
            certificate's write that ended so and the File is empty or holds
            the certificate; False when it is File_Size 0 itself, the File
            then as it was or empty.
    """
    slot: Literal["operational", "issuer-1", "issuer-2"]
    file: ObjectIdentifier
    emptied: bool

class BacnetVerdictUnreadError(BacnetScPortError):
    """The device took VALIDATE_CHANGES, then the read of the port's
    Command_Validation_Result failed (the ``__cause__``). Read it again.

    Attributes:
        port: The Network Port.
    """
    port: ObjectIdentifier

class BacnetScPortRefusedError(BacnetScPortError):
    """The application's own call on its BACnet/SC port was refused for the
    port's state, and changed nothing.

    Attributes:
        instance: The port's instance.
        reason: ``"activation_off"`` (the server's start decided changes
            can't be put in force: see ``sc_port_activation()``),
            ``"takes_no_changes"`` (the port claims a revision below 24,
            shares its link, or its link can't change), ``"hub_lent"`` (the
            port lends a hub, whose certificates are its own configuration's)
            or ``"nothing_waits"`` (an activation with nothing staged).
    """
    instance: int
    reason: Literal["activation_off", "takes_no_changes", "hub_lent", "nothing_waits"]

class BacnetTransportError(BacnetError, OSError):
    """Raised when a transport socket or I/O operation fails.

    Covers a failed bind or listen (B/IP, B/IPv6, ``ScHub.start``), a refused
    or failed dial, other socket errors, an MS/TP serial port that
    doesn't open, whose message names the port, and a router-application
    client's send to a network whose router port is down while another of
    the router's ports runs (``errno.ENETDOWN``, #2875; with none left it is
    ``BacnetStateError``). It is also an ``OSError``:
    ``errno`` is the operating system's code when it reported one, else the
    code for the failure's kind (for example ``errno.EADDRINUSE``), else
    ``None``; ``strerror`` is the message. ``except OSError`` and
    ``except BacnetError`` both catch it. Unlike a bare ``OSError`` it is
    not narrowed to ``ConnectionRefusedError`` and the like, so test
    ``errno``.
    """
    errno: int | None
    strerror: str | None
    sc_untrusted_peer: ScUntrustedPeerInfo | None
    """Untrusted certificate evidence from the actual failed outbound TLS attempt.

    None when unavailable at the verification observation point. This is not
    an authenticated peer or a history of background reconnect failures.
    """
    sc_key_exchange_failure: ScKeyExchangeFailure | None
    """Set when a BACnet/SC dial was refused by this end's key-exchange
    policy (#2871); None otherwise. The message ends with its ``hint``."""
    sc_peer_chain_refusal: ScPeerChainRefusal | None
    """Set when a BACnet/SC dial was refused because the peer presented more
    certificates than this end's ``sc_peer_chain_limit`` (#2891, #2889);
    None otherwise."""

class BacnetStateError(BacnetError, RuntimeError):
    """Raised when a call is refused for the state its component is in
    (#1833): a send on a transport that isn't started or has stopped (a
    router-application client's router closed, say), a second start, a
    channel closed under the call, or a BACnet/SC node whose hub connection
    isn't up. The bindings' own lifecycle checks raise it too (#2819): a
    client, server, endpoint, router or hub called before its start, while
    or after it stops, or started twice, with the message those checks
    have always given. Nothing was done, and the link did not fail:
    ``except BacnetTransportError`` does not catch it. Also a
    ``RuntimeError``, the class those checks raised before, so ``except
    RuntimeError`` still catches them; ``except BacnetError`` now does too,
    so a loop that retries on ``BacnetError`` should let this class through
    (or retry only ``"not_connected"``).

    A request that went out before the client or its link stopped under it
    is not one: it raises ``BacnetError`` whose message says the device may
    have carried it out.

    Attributes:
        state: Which state refused the call: ``"not_running"`` (not started
            yet, or stopped and able to start again), ``"closed"`` (stopped
            for good, or the channel closed), ``"stopping"`` (a stop is under
            way, a stop failed and awaits another ``stop()``, or an abort
            ended it and a start waits for the stop to finish), ``"already_started"`` (a second start, or a change only
            a component not started yet takes, such as adding objects) or
            ``"not_connected"`` (running, but its hub or BBMD isn't
            connected). None on the class.
    """
    state: Literal["already_started", "not_running", "stopping", "not_connected", "closed"] | None


# ---------------------------------------------------------------------------
# Serial ports
# ---------------------------------------------------------------------------

def decode_log_records(result: ReadRangeResult) -> list[dict[str, Any]]:
    """Decode the records of a ``read_range`` result of a log's Log_Buffer
    (#1534).

    Each record is a dict with ``timestamp`` as a ``(date, time)`` pair and
    ``datum``, a dict whose ``kind`` names the choice and whose key of the
    same name holds its value: ``log_status`` (a ``BitString`` naming
    ``LOG_DISABLED``, ``BUFFER_PURGED``, ``LOG_INTERRUPTED``), ``boolean``,
    ``real``, ``enumerated``, ``unsigned``, ``signed``, ``bitstring`` (a
    ``BitString`` of no known type), ``null`` (no value), ``failure`` (``(ErrorClass,
    ErrorCode)`` members), ``time_change`` (seconds), ``any`` (the value's encoding),
    ``values`` (a Trend Log Multiple record's list of such dicts),
    ``notification`` (an Event Log record's event notification, its
    ``event_values`` None or a dict whose ``kind`` names the event type in
    snake case, ``out_of_range``, with each value under its member's name;
    see docs/python-api.md) or ``audit_notification`` (an Audit
    Log record, as ``audit_log_query`` shows it). A choice under a tag the
    standard doesn't assign, a datum, a member value or event values, is
    ``other`` with ``tag``, ``constructed`` and ``data`` (its octets as
    received). A
    Trend Log record adds ``status_flags`` (a ``BitString`` naming
    ``IN_ALARM``, ``FAULT``, ``OVERRIDDEN``, ``OUT_OF_SERVICE``), or None.

    Raises ValueError for a result that isn't a log's Log_Buffer, or whose
    item data doesn't decode as ``item_count`` records, naming the first
    record that fails by index and offset.
    """
    ...

def list_serial_ports() -> list[str]:
    """List the serial ports the operating system reports, as names to pass as
    ``serial_port=`` for ``transport="mstp"`` (``/dev/ttyUSB0``,
    ``/dev/cu.usbserial-1410``, ``COM3``).

    macOS lists them through IOKit, Windows through SetupAPI and the registry,
    and Linux from sysfs, so a port another program has open is listed too.
    An empty list means the system reports none. Raises OSError (or the
    subclass for the failure's kind) if the operating system can't be asked.
    """
    ...

def refresh_logging() -> None:
    """Read the ``logging`` levels again, so that a level lowered since the
    last read forwards the stack's events it now allows.

    The stack's log events go to the logger ``rusty_bacnet.<module path>``,
    ``rusty_bacnet.bacnet_transport.bip`` for ``bacnet_transport::bip``; only
    the crate-level names (``rusty_bacnet.bacnet_transport`` and so on) are
    stable. TRACE goes out at level 5, which importing ``rusty_bacnet`` names
    ``TRACE``. The package logger has a ``NullHandler``, so nothing prints
    until the application configures logging.

    The bridge decides which events to forward from a copy of the levels,
    taken at import, whenever a client, server, hub or endpoint starts, and
    by this function, so a disabled level never takes the GIL. Raised levels
    filter at delivery as well.

    Records arrive from one background thread, in order, shortly after the
    event, and carry the event's fields as ``record.bacnet_fields``. Past
    4,096 waiting records, newer ones are dropped and a warning on
    ``rusty_bacnet`` counts them. At exit, records already queued are
    delivered first (waiting up to two seconds).
    """
    ...


# ---------------------------------------------------------------------------
# B/IP modes (#938)
# ---------------------------------------------------------------------------

@final
class ForeignDevice:
    """A foreign-device registration, for the ``foreign_device=`` keyword of
    ``BACnetClient``, ``BACnetServer`` and ``BipEndpoint`` (B/IP), and of
    ``BACnetClient`` and ``BACnetServer`` with ``transport="ipv6"`` (#1941).

    ``bbmd`` names a B/IP BBMD as ``"ip"``, ``"host"`` or either with
    ``":port"``, or a B/IPv6 one as ``"ip"``, ``"[ip]"`` or ``"[ip]:port"``
    (port 47808 by default; an IPv6 port needs the brackets, since
    ``"2001:db8::10:4780"`` is read as a bare address); the owner's
    transport must match, else its constructor raises ValueError. A host
    name (#2308) serves either transport (B/IPv6 since #2365): it is looked
    up when the owner starts and again alongside its registrations; one
    that doesn't resolve still starts the owner, whose registration waits,
    tried again every 30 seconds. A B/IPv6 owner bound to ``::`` picks its
    source address from the route to the BBMD, so its start fails instead;
    give it an interface to start and wait. A B/IPv6
    BBMD must be a unicast host: an unspecified, multicast, link-local,
    IPv4-mapped or IPv4-compatible address, a zone index or port 0 raises
    ValueError saying which. ``ttl`` is how many seconds the BBMD keeps the
    entry, 1 to 65535. ``renewal`` (B/IP only) is the seconds between
    registrations, at least 0.1 and less than ``ttl``; ``None`` renews at
    half the TTL, which a B/IPv6 foreign device always does (but never more
    often than every 30 s), so a B/IPv6 BBMD with ``renewal`` raises ValueError. Behind NAT,
    renew often so the mapping the BBMD's replies come back on stays open,
    while the TTL stays long. Invalid values raise ValueError, or
    OverflowError for an integer out of range.

    The owner registers at start and renews on its own. Its broadcasts go
    through the BBMD; on B/IP the first few wait for the first registration
    to be answered, and ``foreign_registration()`` reports how it goes. A
    B/IPv6 client needs ``ipv6_device_instance``: a B/IPv6 foreign device
    uses its instance's VMAC. While a B/IPv6 one waits for its BBMD's name,
    its broadcasts raise BacnetError.
    """

    def __new__(cls, bbmd: str, ttl: int = 300, renewal: Optional[float] = None) -> ForeignDevice: ...
    @property
    def bbmd(self) -> str: ...
    @property
    def ttl(self) -> int: ...
    @property
    def renewal(self) -> Optional[float]: ...

@final
class Bbmd:
    """A BBMD set-up, for the ``bbmd=`` keyword of ``BACnetClient``,
    ``BACnetServer`` and ``BipEndpoint`` (B/IP only).

    ``bdt`` lists the BBMDs of the other subnets, each ``"ip:port"`` (its
    broadcasts forwarded by unicast) or ``("ip:port", "mask")``; this BBMD's
    own row is added when missing. ``accept_foreign_devices`` lets foreign
    devices register (default False: every registration is refused).
    ``management_acl`` lists the IPv4 addresses allowed to delete Foreign
    Device Table entries (default: none). ``bdt_persist_path`` names a file
    holding a BDT, 10 octets per row, to start with instead of ``bdt`` when
    it loads; a BDT activated through the registered Network Port is saved
    there. ``alone_on_subnet`` says this BBMD is the only device of its
    B/IP network on its subnet, as behind a NAT router: forwarded and
    distributed broadcasts then go only to its peers and foreign devices,
    not to its own subnet (default False). ``nat_global_address``,
    ``"ip"`` or ``"ip:port"``, runs it behind a NAT router that
    port-forwards that public address to it (Annex J.7.5): the BDT must list
    the address as this BBMD's own row, every row must be two-hop, and the
    Forwarded-NPDUs it builds name that address as their origin.
    ``nat_private_ranges`` lists up to four ``"a.b.c.d/n"`` ranges to count
    as private besides RFC 1918: a foreign device registered from a private
    address has its broadcasts sent on from the global address
    (``"0.0.0.0/0"`` makes that every foreign device). A BDT with rows that
    doesn't list the global address, or has a one-hop row, raises
    ValueError; an empty one serves foreign devices only. The
    registered Network Port serves both as BACnet_IP_NAT_Traversal and
    BACnet_IP_Global_Address. Write-BDT from the network is always refused.
    Invalid values raise ValueError, or OverflowError for an integer out of
    range.
    """

    def __new__(
        cls,
        bdt: Optional[Sequence[str | tuple[str, str]]] = None,
        *,
        accept_foreign_devices: bool = False,
        management_acl: Optional[Sequence[str]] = None,
        bdt_persist_path: Optional[str | os.PathLike[str]] = None,
        alone_on_subnet: bool = False,
        nat_global_address: Optional[str] = None,
        nat_private_ranges: Optional[Sequence[str]] = None,
    ) -> Bbmd: ...
    @property
    def bdt(self) -> list[tuple[str, str]]: ...
    @property
    def accept_foreign_devices(self) -> bool: ...
    @property
    def management_acl(self) -> list[str]: ...
    @property
    def bdt_persist_path(self) -> Optional[pathlib.Path]: ...
    @property
    def alone_on_subnet(self) -> bool: ...
    @property
    def nat_global_address(self) -> Optional[str]: ...
    @property
    def nat_private_ranges(self) -> list[str]: ...

@final
class Multicast:
    """A B/IP multicast group (Annex J.8), for the ``multicast=`` keyword of
    ``BACnetClient``, ``BACnetServer`` and ``BipEndpoint`` (B/IP only).

    ``group`` is a class D IPv4 address. The owner's broadcasts go to the
    group, and it takes broadcasts only from the group, never a subnet
    broadcast; unicast is unchanged. ``ttl``, 1 to 255 (default 1), is the
    multicast TTL: 1 keeps the group on the local network, so raise it for a
    group that spans IP routers, which must forward multicast. ``port`` is
    the group's UDP port, by default the owner's own; several owners on one
    host at one address need their own ports and a shared group port.

    ``group`` can't be in 224.0.0.0/24, the block reserved for local
    network control.

    Multicast needs an explicit ``interface`` (not ``"0.0.0.0"``), a port
    for the group (``port=0`` needs ``Multicast(port=...)``), and can't be
    combined with ``share_port_by_address=True`` or ``foreign_device=``:
    the owner's constructor raises ValueError. With ``bbmd=`` the owner is
    the BBMD that serves the group (Annex J.8.3): it forwards the group's
    broadcasts to its BDT and foreign devices and theirs to the group, and
    its own BDT row must have the mask 255.255.255.255, or start raises. A
    registered Network Port serves the group as BACnet_IP_Multicast_Address
    (0.0.0.0 when off), writable when the server answers ReinitializeDevice;
    on a BBMD a written group is activated together with the BDT written
    beside it, both or neither (#1963). A group changed that way lasts until
    the process exits, and isn't saved. Two ``Multicast`` values with the same settings
    compare and hash equal. Invalid values raise ValueError, or
    OverflowError for an integer out of range. Windows multicast is
    untested.
    """

    def __new__(cls, group: str, *, ttl: int = 1, port: Optional[int] = None) -> Multicast: ...
    @property
    def group(self) -> str: ...
    @property
    def ttl(self) -> int: ...
    @property
    def port(self) -> Optional[int]: ...

@type_check_only
class ForeignRegistrationStatus(TypedDict):
    """A foreign device's registration, as ``foreign_registration()``
    reports it. ``registered`` is whether a lease is live; the lease starts
    at the earliest send a success could answer, so it never outlasts the
    BBMD's. ``lease_remaining`` and ``next_attempt_in`` are seconds, or None.
    ``last_bbmd``, ``last_result`` (the BVLC result code, 0x0030 for a
    refusal) and ``last_outcome`` (``"pending"``, ``"accepted"``,
    ``"refused"``, ``"timed_out"``, ``"local_error"`` or ``"cancelled"``)
    describe the latest attempt and clear when the owner stops. Those fields
    are separate from the live lease: ``registered`` does not imply the
    latest attempt was accepted, and can remain true during a pending,
    refused or timed-out renewal. The totals
    survive it: ``lapses`` counts leases that ran out with no newer success,
    and ``renewal_hints`` the BBMD's Distribute-Broadcast-To-Network NAKs,
    each of which brings the next attempt forward. A BBMD named by host name
    (#2308) counts its lookups in ``bbmd_lookups``, the failed ones in
    ``bbmd_lookup_failures``, and names why the newest failed in
    ``last_bbmd_lookup_failure`` (``"not_resolved"``, ``"timed_out"`` after
    10 seconds, ``"no_ipv4_address"``, ``"unusable_address"``,
    ``"abandoned"``, or ``"other"`` for a failure this version doesn't
    name), None once one succeeds and cleared when the owner
    stops. ``waiting_for_bbmd`` is true while that name hasn't resolved yet:
    no attempt is due, and it is tried again 30 seconds after each
    failure."""
    registered: bool
    lease_remaining: Optional[float]
    next_attempt_in: Optional[float]
    last_bbmd: Optional[str]
    last_result: Optional[int]
    last_outcome: Optional[str]
    attempts: int
    accepted: int
    refused: int
    lapses: int
    renewal_hints: int
    bbmd_lookups: int
    bbmd_lookup_failures: int
    last_bbmd_lookup_failure: Optional[Literal[
        "not_resolved", "timed_out", "no_ipv4_address", "unusable_address", "abandoned",
        "other"]]
    waiting_for_bbmd: bool


@type_check_only
class Bip6ForeignRegistrationStatus(TypedDict):
    """A B/IPv6 foreign device's registration, as ``foreign_registration()``
    reports it on a ``transport="ipv6"`` owner (#2365). ``bbmd`` is the
    address in use, ``"[ip]:port"``, or
    None while a host name hasn't resolved yet, when ``waiting_for_bbmd`` is
    true. ``bbmd_name`` is the host name the BBMD is known by,
    ``"host:port"`` (configured, or written to FD_BBMD_Address), or None for
    a BBMD known by address; a waiting device waits for it. While waiting,
    nothing is registered, broadcasts are refused with BacnetStateError
    (``state`` ``"not_connected"``) and counted in ``broadcasts_refused``,
    and the name is tried again 30 seconds after
    each failure. ``bbmd_lookups``, ``bbmd_lookup_failures`` and
    ``last_bbmd_lookup_failure`` are as in ``ForeignRegistrationStatus``,
    with ``"no_ipv6_address"`` for a name with no IPv6 address. The
    ``previous_release*`` totals count the deletions asked of BBMDs the
    device moved away from, by ``release_previous_bbmd``: released,
    refused, or unanswered. ``registrations_sent`` counts the
    Register-Foreign-Device messages sent. The BBMD's answer to the latest
    one (#2388) reads as on B/IP: ``last_outcome`` is ``"accepted"`` or
    ``"refused"``, with ``last_result`` the BVLC result code (0x0090 for a
    refusal), or ``"timed_out"`` when its renewal went first, the BBMD
    silent, or an activation's registration did after 3 s of silence, with
    ``last_result`` None; both are None before the BBMD's first answer, and
    clear when the BBMD changes, while waiting, and when the owner stops.
    ``last_outcome_age`` is how many seconds ago that outcome came,
    ``unanswered`` how many registrations in a row the BBMD left unanswered,
    and ``refused`` counts its refusals. The totals survive a stop; outside
    ``foreign_device=`` they are 0."""
    bbmd: Optional[str]
    bbmd_name: Optional[str]
    waiting_for_bbmd: bool
    bbmd_lookups: int
    bbmd_lookup_failures: int
    last_bbmd_lookup_failure: Optional[Literal[
        "not_resolved", "timed_out", "no_ipv6_address", "unusable_address", "abandoned",
        "other"]]
    previous_releases: int
    previous_released: int
    previous_release_refused: int
    previous_release_unanswered: int
    broadcasts_refused: int
    registrations_sent: int
    last_outcome: Optional[Literal["accepted", "refused", "timed_out"]]
    last_result: Optional[int]
    last_outcome_age: Optional[float]
    refused: int
    unanswered: int


@type_check_only
class BdtEntry(TypedDict):
    """One entry of a Network Port's BBMD_Broadcast_Distribution_Table, as
    a read of the property gives it (#2690). ``address`` is the BBMD in
    the ``"ip:port"`` text ``read_bdt()`` uses for IPv4, ``"[v6]:port"``
    for IPv6 and ``"name:port"`` for a host name; ``None`` when the entry
    names no host. ``broadcast_mask`` is dotted text, ``None`` when the
    entry has none. The value's ``.octets`` are the exact form.
    ``PropertyValue.bdt(rows)`` builds a table to write from these rows
    (#2710); a row whose ``address`` is ``None``, or names a host the
    host-name rule refuses, doesn't build. Rows aren't accepted as
    ``Bbmd(bdt=)`` input, which configures this device's own BBMD."""
    address: str | None
    broadcast_mask: str | None

@type_check_only
class FdtEntry(TypedDict):
    """A Foreign Device Table entry, as ``read_fdt()`` returns it, and as
    a read of a Network Port's BBMD_Foreign_Device_Table gives each entry
    (``address`` then ``"[v6]:port"`` for an IPv6 registrant).
    ``seconds_remaining`` is what the BBMD reports, its grace period
    included."""
    address: str
    ttl: int
    seconds_remaining: int

@type_check_only
class ScHubConnection(TypedDict):
    """A BACnet/SC Network Port's record of its connection to one hub, as a
    read of SC_Primary_Hub_Connection_Status or
    SC_Failover_Hub_Connection_Status gives it (#2852).
    ``connection_state`` is ``"not_connected"``, ``"connected"``,
    ``"disconnected_with_errors"`` or ``"failed_to_connect"``, or the
    number of a state those don't name. Each timestamp is a
    ``BACnetDateTime``, 255 in every field when unspecified. ``error`` is
    ``(ErrorClass, ErrorCode)``, ``None`` without one; ``error_details``
    is the device's text, as sent."""
    connection_state: str | int
    connect_timestamp: BACnetDateTime
    disconnect_timestamp: BACnetDateTime
    error: tuple[ErrorClass, ErrorCode] | None
    error_details: str | None

@type_check_only
class ScHubFunctionConnection(TypedDict):
    """One connection a BACnet/SC port's hub function accepted, as a read
    of SC_Hub_Function_Connection_Status gives each element (#2852): the
    fields of ``ScHubConnection``, and the peer. ``peer_address`` is
    ``"ip:port"``, ``"[v6]:port"`` or ``"name:port"`` (``None`` when it
    names no host); ``peer_vmac`` the six octets and ``peer_uuid`` the
    sixteen of the device UUID the peer claimed."""
    connection_state: str | int
    connect_timestamp: BACnetDateTime
    disconnect_timestamp: BACnetDateTime
    peer_address: str | None
    peer_vmac: bytes
    peer_uuid: bytes
    error: tuple[ErrorClass, ErrorCode] | None
    error_details: str | None

@type_check_only
class ScDirectConnection(TypedDict):
    """One direct connection of a BACnet/SC port, as a read of
    SC_Direct_Connect_Connection_Status gives each element (#2852): the
    ``uri`` the port dialled, empty for one it accepted, then the fields
    of ``ScHubFunctionConnection``, the peer's ``None`` where the record
    leaves them out."""
    uri: str
    connection_state: str | int
    connect_timestamp: BACnetDateTime
    disconnect_timestamp: BACnetDateTime
    peer_address: str | None
    peer_vmac: bytes | None
    peer_uuid: bytes | None
    error: tuple[ErrorClass, ErrorCode] | None
    error_details: str | None

@type_check_only
class ScFailedConnectionRequest(TypedDict):
    """One connection request a BACnet/SC port or its hub function refused,
    as a read of SC_Failed_Connection_Requests gives each element (#2852):
    when, from whom (the VMAC and UUID ``None`` where the record leaves
    them out), the error and its details."""
    timestamp: BACnetDateTime
    peer_address: str | None
    peer_vmac: bytes | None
    peer_uuid: bytes | None
    error: tuple[ErrorClass, ErrorCode]
    error_details: str | None

@type_check_only
class Health(TypedDict):
    """A ``BACnetHealth`` value, as a read of a Network Port's
    Current_Health or Command_Validation_Result gives it (#2852): when,
    the result as ``(ErrorClass, ErrorCode)``, the property it is about
    (``None`` for none) and the device's details."""
    timestamp: BACnetDateTime
    result: tuple[ErrorClass, ErrorCode]
    property: PropertyIdentifier | None
    details: str | None


# ---------------------------------------------------------------------------
# Client
# ---------------------------------------------------------------------------

# Private structural helpers used only by the installed stub; no runtime classes.
class _DeviceReadBatchResult(TypedDict):
    request_index: int
    device_instance: int
    value: PropertyValue | None
    error: BacnetError | None

class _DeviceRpmBatchResult(TypedDict):
    request_index: int
    device_instance: int
    results: list[ReadAccessResult] | None
    error: BacnetError | None

class _DeviceWriteBatchResult(TypedDict):
    request_index: int
    device_instance: int
    error: BacnetError | None


@final
class ScReconnect:
    """Frozen SC client retry settings, copied when passed to BACnetClient.

    Delays must be nonzero, initial <= maximum, and maximum <= 600,000 ms
    (ten minutes, the most Annex AB.6.1 lets the reconnect wait grow to).
    Invalid settings raise ValueError; unsigned integer overflow raises
    OverflowError. Validation is not deployment qualification.

    After a lost connection each round waits its backoff, then tries the
    primary hub and, when that fails, the failover hub. max_retries bounds
    the rounds; 0 turns recovery off (the initial connection and primary
    restoration still run). None keeps going while a hub can be dialled and
    needs initial_delay_ms >= 1000, else ValueError.
    """
    def __new__(
        cls, *, initial_delay_ms: int = 10000,
        max_delay_ms: int = 600000, max_retries: int | None = 10,
    ) -> ScReconnect: ...
    @property
    def initial_delay_ms(self) -> int: ...
    @property
    def max_delay_ms(self) -> int: ...
    @property
    def max_retries(self) -> int | None: ...


@final
class ScCertificateMetadata:
    """Frozen informational metadata; ASCII-escaped fields are at most 1024 bytes."""
    @property
    def subject(self) -> str: ...
    @property
    def issuer(self) -> str: ...
    @property
    def not_before_unix(self) -> int: ...
    @property
    def not_after_unix(self) -> int: ...
    @property
    def public_key_algorithm_oid(self) -> str: ...
    @property
    def signature_algorithm_oid(self) -> str: ...
    @property
    def text_truncated(self) -> bool: ...
    @property
    def subject_alt_names(self) -> tuple[ScSubjectAltName, ...]:
        """The DNS, URI, email and IP Subject Alternative Names, in
        certificate order (#2022); other name forms are left out."""
        ...

@final
class ScSubjectAltName:
    """One Subject Alternative Name exactly as the certificate wrote it:
    no case folding, wildcards such as ``*.example.com`` as written. Compare
    ``value`` for equality, never by suffix. Frozen; its repr shows the
    kind only."""
    @property
    def kind(self) -> Literal["dns", "uri", "email", "ip"]: ...
    @property
    def value(self) -> str | ipaddress.IPv4Address | ipaddress.IPv6Address:
        """A ``str``, or an ``ipaddress`` address for an ``ip`` name."""
        ...

@final
class ScInspectionFinding:
    """Frozen local interpretation finding; never a TLS acceptance decision."""
    @property
    def area(self) -> Literal["certificate", "san", "key_usage", "extended_key_usage"]: ...
    @property
    def kind(self) -> Literal["malformed", "duplicate", "unsupported", "truncated"]: ...

@final
class ScExtensionInspection:
    """Frozen bounded display. Read certificate findings alongside these values."""
    @property
    def assessed(self) -> bool: ...
    @property
    def present(self) -> bool: ...
    @property
    def values(self) -> tuple[str, ...]: ...

@final
class ScInspectedCertificate:
    """Frozen exact DER fingerprint and optional interpretation, without retained DER."""
    @property
    def role(self) -> Literal["identity", "peer_trust"]: ...
    @property
    def index(self) -> int: ...
    @property
    def sha256(self) -> bytes: ...
    @property
    def spki_sha256(self) -> str | None:
        """The key pin of the certificate's public key (#2855), as
        ``sc_hub_key_pins`` takes it: ``"spki-sha256:"`` and 64 lowercase
        hex digits; ``None`` when the certificate does not parse. Take a
        hub's pin from its certificate file this way, never from a dial
        that was refused."""
        ...
    @property
    def metadata(self) -> ScCertificateMetadata | None: ...
    @property
    def validity(self) -> Literal["unavailable", "invalid_interval", "not_yet_valid", "expired", "within_interval"]: ...
    @property
    def expiry(self) -> Literal["not_assessed", "none", "warning", "alarm"]: ...
    @property
    def san(self) -> ScExtensionInspection: ...
    @property
    def key_usage(self) -> ScExtensionInspection: ...
    @property
    def extended_key_usage(self) -> ScExtensionInspection: ...
    @property
    def ca(
        self,
    ) -> Literal["not_assessed", "absent", "ca", "not_ca", "unreadable", "too_many_extensions"]:
        """Whether the certificate says it is a CA's, from its basic
        constraints (#2852): ``"absent"`` for no such extension, which TLS
        reads as not a CA's; ``"not_assessed"`` when the certificate does
        not parse. An operational certificate is not a CA's; an issuer's
        is."""
        ...
    @property
    def findings(self) -> tuple[ScInspectionFinding, ...]: ...

@final
class ScKeyFilePermissions:
    """Frozen Unix read-mode observations from the opened key file; no ACL audit."""
    @property
    def group_readable(self) -> bool: ...
    @property
    def world_readable(self) -> bool: ...

@final
class ScPemInspection:
    """Frozen owned offline data. No credential bytes, client or TLS policy is retained."""
    @property
    def inspected_at_unix(self) -> int: ...
    @property
    def peer_trust_supplied(self) -> bool: ...
    @property
    def certificates(self) -> tuple[ScInspectedCertificate, ...]: ...
    @property
    def key_consistency(self) -> Literal["not_assessed", "match", "mismatch", "unusable", "unknown"]: ...
    @property
    def key_file_permissions(self) -> ScKeyFilePermissions | None: ...
    @property
    def direct_issuer(self) -> Literal["not_assessed", "direct", "not_direct", "unknown"]:
        """Whether a ``peer_trust`` certificate signed the identity leaf
        directly (its subject is the leaf's issuer and the leaf's signature
        verifies with its key). ``not_assessed`` without peer trust;
        ``unknown`` when the leaf can't be parsed or a candidate's signature
        algorithm is unsupported. Informational: it changes no acceptance."""
        ...
    @property
    def direct_issuer_index(self) -> int | None:
        """Zero-based ``peer_trust`` index of the CA that signed the leaf
        when ``direct_issuer`` is ``direct``; else None."""
        ...

def inspect_sc_pem(
    identity_pem: bytes | bytearray, *, peer_trust_pem: bytes | bytearray | None = None,
    private_key_pem: bytes | bytearray | None = None, inspected_at_unix: int | None = None,
) -> ScPemInspection:
    """Inspect bounded PEM bytes synchronously. Time is a signed 64-bit integer second.

    ValueError: malformed/empty/oversized supplied PEM, a private key input holding
    more than one key, or a key in a form a connect can't use (encrypted, OpenSSH),
    as SC startup refuses them. TypeError: wrong input type,
    including bool time. OverflowError: time outside the signed 64-bit range.
    DER defects and key/date observations are returned in the report.
    """
    ...

def inspect_sc_pem_files(
    identity_path: str | os.PathLike[str], *, peer_trust_path: str | os.PathLike[str] | None = None,
    private_key_path: str | os.PathLike[str] | None = None, inspected_at_unix: int | None = None,
) -> ScPemInspection:
    """Read selected files once and inspect them without network I/O; OSError retains errno.

    None time samples the clock once. A later connection may read changed files.
    Same interpretation and input limits as inspect_sc_pem; no chmod or startup gate.
    """
    ...

@final
class ScPeerCertificate:
    """Frozen original DER and optional display interpretation."""
    @property
    def der(self) -> bytes: ...
    @property
    def metadata(self) -> ScCertificateMetadata | None: ...
    @property
    def inspection_error(self) -> Literal["certificate_parse_failed"] | None: ...

@final
class ScUntrustedPeerInfo:
    """Frozen, owned untrusted certificates from one failed outbound TLS attempt.

    No accepted connection identity or verification result is implied. Missing
    evidence does not prove that the peer sent no certificates. Metadata is
    informational; retaining this value owns no network resources. It keeps
    the leaf first and at most one certificate more than the node's peer
    chain limit: a longer chain is refused on its count (#2891), which the
    error's message names. The repr counts the certificates kept
    (`kept_certificates`).
    """
    @property
    def peer_address(self) -> str: ...
    @property
    def server_name(self) -> str: ...
    @property
    def certificates(self) -> tuple[ScPeerCertificate, ...]: ...

ScHubNameCheck = Literal["required", "off"]
"""Whether a BACnet/SC node's hub dials check that the hub's certificate
names the host its URL dials (#2855). ``"required"``, the default, refuses a
certificate that does not; ``"off"`` accepts it once every other check has
passed, and logs a warning for each connection."""

ScKeyExchangePolicy = Literal["prefer-hybrid", "classical-only", "hybrid-required"]
"""The TLS key-exchange policy of a BACnet/SC connection (#2871).

``"prefer-hybrid"`` (the default) offers hybrid post-quantum groups first and
still accepts a classical one. ``"classical-only"`` is for a peer or a
middlebox known to mishandle the larger hybrid offer, never an answer to one
failed handshake. ``"hybrid-required"`` refuses a peer without a hybrid group
and is outside the profile every BACnet/SC device must support.
"""

ScAuthenticationPolicy = Literal["any-supported", "ml-dsa-required"]
"""The TLS authentication policy of a BACnet/SC connection (#2872).

``"any-supported"`` (the default) verifies every signature scheme the stack
supports, ML-DSA and classical alike. ``"ml-dsa-required"`` signs with and
verifies ML-DSA-65 and ML-DSA-87 alone: this end's CA certificates, its own
chain and its key must be one of the two, and a peer whose certificates or
key are not is refused. It needs the ``"hybrid-required"`` key-exchange
policy and is outside the profile every BACnet/SC device must support, so
both ends of a connection must be set up for it.
"""

@type_check_only
class ScCertificateAlgorithms(TypedDict):
    """One certificate's two algorithms, by name."""
    public_key: str
    signature: str

@type_check_only
class ScTlsReport(TypedDict):
    """What one BACnet/SC TLS connection negotiated (#2871). The same names
    are used by the ``bacnet`` tool and its MCP server.

    Only ``leaf`` describes authentication, and only the leaf certificate:
    the path above it is not judged. ``presented`` holds the other
    certificates the peer sent, in the order sent and not verified.
    """
    side: Literal["dialled", "accepted"]
    key_exchange_policy: ScKeyExchangePolicy
    key_exchange_policy_note: str | None
    """Set for a policy other than the default: what it gives up, or that a
    configured ``"prefer-hybrid"`` fell back."""
    key_exchange_fips_fallback: bool
    """True when the policy is ``"classical-only"`` because the
    configuration asked for ``"prefer-hybrid"`` and the TLS library's FIPS
    module cannot run ML-KEM on this CPU."""
    authentication_policy: ScAuthenticationPolicy
    """This end's authentication policy at the handshake (#2872)."""
    authentication_policy_note: str | None
    """Set for a policy other than the default: what it refuses."""
    key_exchange_group: str | None
    """The group's IANA name, such as ``"X25519MLKEM768"``; its code point
    when it has no name here; None when the TLS library named none."""
    key_exchange_kind: Literal["hybrid", "classical", "unknown"]
    tls_version: str | None
    """``"TLS 1.3"``."""
    cipher_suite: str | None
    """The suite's IANA name, such as ``"TLS_AES_256_GCM_SHA384"``."""
    handshake: Literal["full", "resumed", "unknown"]
    hello_retry: bool | None
    """Whether a full handshake took a HelloRetryRequest; None when the TLS
    library does not say (a resumed handshake)."""
    leaf: ScCertificateAlgorithms
    leaf_authentication: Literal["leaf-post-quantum", "leaf-classical", "unknown"]
    presented: list[ScCertificateAlgorithms]
    presented_omitted: int
    peer_name: Literal["matched", "not-matched", "not-observed", "not-checked"]
    """Whether the peer's certificate named the host this end dialled
    (#2855): ``"not-matched"`` only on a hub dial with the hub name check
    off, ``"not-observed"`` on a resumed session (checked when it began),
    ``"not-checked"`` when this end accepted the connection."""
    key_pin: Literal["matched", "none-set"]
    """``"matched"`` when the peer's key matched one of the hub key pins.
    With pins set, a key that matched none was refused."""
    peer_chain_limit: int
    """This end's ``sc_peer_chain_limit`` when the connection was made
    (#2902): the most certificates the peer could present, its leaf
    included. Kept with the session, so a later configuration does not
    change it."""
    peer_signature_scheme: str
    """The signature scheme of the peer's handshake signature (its
    CertificateVerify, #2904) by IANA name, such as
    ``"ecdsa_secp256r1_sha256"`` or ``"mldsa65"``; its code point when it
    has no name here; ``"not-observed"`` on a resumed session, which
    carries none (the peer signed when the session began)."""

@type_check_only
class ScKeyExchangeFailure(TypedDict):
    """A handshake refused by this end's key-exchange policy (#2871).

    The apparent cause travels unauthenticated, so a station on the network
    path can produce it. ``hint`` says what to check; a failed handshake is
    never by itself a reason to lower the policy.
    """
    kind: Literal["no-common-group", "refused-offer", "outside-policy", "other"]
    policy: ScKeyExchangePolicy
    negotiated: str | None
    """For ``outside-policy``: the group the handshake settled on, if named."""
    detail: str
    hint: str

@type_check_only
class ScPeerChainRefusal(TypedDict):
    """A peer's certificate chain this end refused for its length (#2891,
    #2889). Refused on the count alone, before any certificate in it was
    checked, so it says nothing about whether the chain is trusted."""
    presented: int
    """How many certificates the peer presented, its leaf included."""
    limit: int
    """This end's ``sc_peer_chain_limit``."""

@type_check_only
class ScHubSession(TypedDict):
    """One registered hub client and what its TLS handshake negotiated."""
    vmac: str
    """Six octets as hex, colon-separated."""
    device_uuid: str
    """Sixteen octets as hex."""
    peer_address: str
    tls: ScTlsReport

@final
class ScPeerInfo:
    """Frozen historical observation; does not retain a client or socket."""
    @property
    def connection_id(self) -> int: ...
    @property
    def observed_at_unix(self) -> float: ...
    @property
    def peer_address(self) -> str: ...
    @property
    def server_name(self) -> str: ...
    @property
    def handshake_kind(self) -> Literal["full", "resumed", "unknown"]: ...
    @property
    def protocol_version(self) -> str | None: ...
    @property
    def cipher_suite(self) -> str | None: ...
    @property
    def tls(self) -> ScTlsReport:
        """What the handshake negotiated, with the names every surface uses
        (#2871). ``protocol_version`` and ``cipher_suite`` keep the TLS
        library's own spellings; ``tls`` has the IANA names."""
        ...
    @property
    def key_exchange_group(self) -> str | None:
        """The key-exchange group's IANA name, such as ``"X25519MLKEM768"``."""
        ...
    @property
    def key_exchange_kind(self) -> Literal["hybrid", "classical", "unknown"]: ...
    @property
    def key_exchange_policy(self) -> ScKeyExchangePolicy:
        """This end's policy at the handshake."""
        ...
    @property
    def authentication_policy(self) -> ScAuthenticationPolicy:
        """This end's authentication policy at the handshake (#2872)."""
        ...
    @property
    def hello_retry(self) -> bool | None:
        """Whether a full handshake took a HelloRetryRequest; None when the
        TLS library does not say."""
        ...
    @property
    def leaf_sha256(self) -> bytes: ...
    @property
    def certificates(self) -> tuple[ScPeerCertificate, ...]: ...

@final
class ScEvent:
    """One SC hub-connector event (#1829), frozen. Fields that don't apply
    to the event's kind are None.

    Recovery runs in rounds that try the primary, then the failover hub.
    Losing the primary reads ``disconnected``, then per round
    ``reconnect_attempt`` and ``connect_failed`` for the primary, and
    ``reconnect_attempt``, ``failover_engaged`` and ``connected`` (or
    ``connect_failed``) for the failover hub. Both attempts of a round share
    its number and its one backoff. ``failover_engaged`` comes once the
    failover dial succeeds, before its handshake, and can repeat once per
    round. A primary
    restore reads ``primary_restored``, then ``connected`` on the primary;
    each failed restore probe, at most one per restore interval, reads
    ``primary_restore_failed`` (#1828).
    """
    @property
    def kind(self) -> Literal["connected", "disconnected", "connect_failed",
                              "reconnect_attempt", "failover_engaged",
                              "primary_restored", "primary_restore_failed",
                              "reconnect_gave_up", "other"]: ...
    @property
    def hub(self) -> Literal["primary", "failover"] | None:
        """The hub connected to, lost, failed or being dialled; ``primary``
        for ``primary_restore_failed``."""
        ...
    @property
    def hub_vmac(self) -> bytes | None:
        """The hub's VMAC from its Connect-Accept, on ``connected``."""
        ...
    @property
    def cause(self) -> Literal["local_close", "peer_close", "heartbeat_timeout",
                               "websocket", "websocket_closed", "tls", "nak",
                               "dial_timeout", "connect_accept_timeout",
                               "upgrade_refused", "malformed_result",
                               "unexpected_connect_reply", "rejection_expired",
                               "other"] | None:
        """Why a ``disconnected`` link ended, or a ``connect_failed`` attempt
        or ``primary_restore_failed`` probe failed. ``peer_close``: a
        Disconnect-Request from the hub; ``websocket_closed``: the hub closed
        the WebSocket with ``close_status`` (#2438); ``dial_timeout``: the
        dial (host lookup, TCP, TLS, WebSocket upgrade) ran out of time;
        ``connect_accept_timeout``: the hub never answered the
        Connect-Request; ``upgrade_refused``: the server answered the
        upgrade with ``http_status`` (#1839). ``cause_code`` names it."""
        ...
    @property
    def cause_code(self) -> ErrorCode | None:
        """The BACnet error code that names the cause (Annex AB.7.5): a NAK's
        own code, or the BACnet/SC connection code for a DNS, TCP, TLS, HTTP
        or WebSocket failure, such as ``TCP_CONNECTION_REFUSED`` or
        ``WEBSOCKET_ENDPOINT_LEAVES``. None when no code applies, as for a
        local close or a heartbeat timeout (#2438)."""
        ...
    @property
    def close_status(self) -> int | None:
        """The status in the hub's WebSocket close frame, for a
        ``websocket_closed`` cause, such as 1001 for a hub going away."""
        ...
    @property
    def dial_stage(self) -> Literal["host_lookup", "tcp_connect", "tls",
                                    "websocket_upgrade", "other"] | None:
        """Where a ``dial_timeout`` dial stalled; None when it did not say."""
        ...
    @property
    def http_status(self) -> int | None:
        """The HTTP status of an ``upgrade_refused``, such as a proxy's 502."""
        ...
    @property
    def cause_detail(self) -> str | None:
        """Diagnostic text for a ``websocket``, ``tls`` or ``other`` cause; not stable."""
        ...
    @property
    def error_class(self) -> ErrorClass | None:
        """The NAK's error class, for a ``nak`` cause."""
        ...
    @property
    def error_code(self) -> ErrorCode | None:
        """The NAK's error code, for a ``nak`` cause."""
        ...
    @property
    def key_exchange_failure(self) -> ScKeyExchangeFailure | None:
        """For a ``tls`` cause that is a refusal by this end's key-exchange
        policy (#2871); None for every other cause."""
        ...
    @property
    def peer_chain_refusal(self) -> ScPeerChainRefusal | None:
        """For a ``tls`` cause that is this end refusing the hub's chain for
        its length (#2889); None for every other cause."""
        ...
    @property
    def attempt(self) -> int | None:
        """The reconnect round, starting at 1 and saturating at 2**32 - 1.
        For ``reconnect_gave_up``, the last round dialled, or zero."""
        ...
    @property
    def backoff(self) -> float | None:
        """Seconds waited before the round containing this ``reconnect_attempt``."""
        ...

@final
class ScLinkStatus:
    """A frozen snapshot of the SC hub link (#1829)."""
    @property
    def state(self) -> Literal["disconnected", "connecting", "connected", "disconnecting"]: ...
    @property
    def active_hub(self) -> Literal["primary", "failover"] | None:
        """The hub in use or, while reconnecting, being dialled; None before
        the first attempt."""
        ...
    @property
    def hub_vmac(self) -> bytes | None:
        """The connected hub's VMAC; None while not connected."""
        ...
    @property
    def heartbeat_age(self) -> float | None:
        """Seconds since the last message from the hub; None while not connected."""
        ...
    @property
    def heartbeat_rtt(self) -> float | None:
        """Round-trip seconds of the latest answered Heartbeat-Request on
        this connection; None until one is answered."""
        ...

@final
class ScEventIterator:
    """Async iterator over ``ScEvent`` from one ``connection_events()`` call.

    The connector never waits for it: an iterator more than 64 events behind
    loses the oldest and adds them to ``missed``. A cancel that lands while an
    event is being delivered, as a timed-out ``asyncio.wait_for`` does, puts
    the event back: the next ``__anext__`` returns it first. Concurrent
    ``__anext__`` calls complete one at a time. Read it from one running event
    loop (``asyncio.run`` is fine): an item on its way to a read whose loop
    stops for good holds up later reads, which raise one ``RuntimeWarning``
    after 5 s and keep waiting. Iteration ends when the client stops.
    """
    def __aiter__(self) -> ScEventIterator: ...
    def __anext__(self) -> Awaitable[ScEvent]: ...
    @property
    def missed(self) -> int:
        """Events lost so far: because this iterator fell behind the
        connector, or dropped on the way to a read, as when its event loop closed first."""
        ...

@final
class Frame:
    """One frame the owner's transport sent or received, frozen at capture.

    The octets are raw; ``decode_frame(frame.octets, frame.link)`` gives the
    decoded header summary. ``local_address`` and ``peer`` use one form per
    link (see "Raw frame observation" in docs/python-api.md)."""
    @property
    def monotonic(self) -> float:
        """Capture time in seconds on the clock and origin of
        ``time.monotonic()``, so ``time.monotonic() - frame.monotonic`` is
        the frame's age. It never decreases within a subscription.

        The first ``frames()`` call in the process pairs the capture clock
        with ``time.monotonic()`` once, and each capture converts by its
        offset from that pair. Both read the same OS clock on Linux
        (``CLOCK_MONOTONIC``), on macOS (``mach_absolute_time``) and on
        Windows from Python 3.13 (``QueryPerformanceCounter``); neither
        counts system sleep on Linux or macOS, both count it on Windows. On
        Windows with Python 3.11 or 3.12, ``time.monotonic()`` reads
        ``GetTickCount64`` instead: it also counts sleep, but moves in 10-16
        ms steps, so a value can sit up to one step away from it, and the two
        counters are not guaranteed to stay in step over a long run."""
        ...
    @property
    def timestamp(self) -> float:
        """Capture time as POSIX seconds from the wall clock, as
        ``time.time()``: comparable with other machines' clocks, but a clock
        adjustment can move it either way, so order frames by ``monotonic``."""
        ...
    @property
    def direction(self) -> Literal["inbound", "outbound", "other"]:
        """``"inbound"`` or ``"outbound"`` (``"other"`` only for a direction a
        later release adds)."""
        ...
    @property
    def link(self) -> Literal["bip", "ipv6", "sc", "mstp", "other"]:
        """The link, as the ``transport=`` argument spells it; ``"other"``
        for a link no Python owner runs."""
        ...
    @property
    def local_address(self) -> str:
        """This node's address on the link when the subscription began, in
        the form ``peer`` uses for that link: ``"ip:port"`` on B/IP,
        ``"[ip]:port"`` on B/IPv6 (the UDP socket, not the VMAC), the VMAC
        in colon hex on SC, the station in decimal on MS/TP."""
        ...
    @property
    def peer(self) -> str:
        """The other end on the link: the datagram's source or destination
        on B/IP (``"ip:port"``) and B/IPv6 (``"[ip]:port"``, the form
        ``resolve_vmac`` takes), the hub connection on SC (``"primary"`` or
        ``"failover"``, as ``ScEvent.hub``), the station in decimal on
        MS/TP (``"255"`` for a broadcast). The next hop, not a forwarded
        frame's original source."""
        ...
    @property
    def octets(self) -> bytes:
        """The frame as the link carries it, malformed received datagrams
        included."""
        ...
    @property
    def missed_before(self) -> int:
        """Frames this subscription missed just before this one: dropped by
        its full queue (which keeps the oldest frames and drops the newest),
        or lost on the way to Python together with the gap such a frame
        carried. A frame redelivered after a cancelled read keeps its value.
        Summed over the frames received, plus any lost after the last one,
        it is ``FrameIterator.missed``."""
        ...
    def __repr__(self) -> str:
        """Direction, link, peer and length; never the octets."""
        ...

@final
class FrameSummary:
    """Frozen offline header summary. Missing fields are None.

    parse_error reports header decoding failures, while problem also reports
    valid protocol refusals. Service parameters are not exhaustively validated.
    original_source is the originating address a BBMD wrote into a B/IP
    Forwarded-NPDU, or a B/IPv6 Forwarded-NPDU or Forwarded-Address-Resolution;
    Frame.peer is the actual transport peer. Neither field proves the sender's
    identity or its path. Summaries compare and hash by value. A summary holds
    its fields only, never the frame's octets: copy and pickle carry those
    fields and nothing else.
    """
    def __repr__(self) -> str: ...
    def __eq__(self, other: object, /) -> bool: ...
    def __hash__(self) -> int: ...
    @property
    def link_message(self) -> str:
        """BVLC function or MS/TP frame type, such as original-unicast-npdu.

        Not the data link; that is Frame.link."""
        ...
    @property
    def broadcast(self) -> bool: ...
    @property
    def link_source(self) -> str | None: ...
    @property
    def link_destination(self) -> str | None: ...
    @property
    def original_source(self) -> str | None: ...
    @property
    def snet(self) -> int | None: ...
    @property
    def dnet(self) -> int | None: ...
    @property
    def routed_source(self) -> str | None: ...
    @property
    def routed_destination(self) -> str | None: ...
    @property
    def network_message(self) -> str | None: ...
    @property
    def pdu(self) -> str | None: ...
    @property
    def invoke_id(self) -> int | None: ...
    @property
    def service(self) -> str | None: ...
    @property
    def problem(self) -> str | None: ...
    @property
    def parse_error(self) -> str | None: ...
    @property
    def device(self) -> int | None: ...

@final
class FieldNode:
    """One immutable decoded field, with its source span.

    Two nodes are equal, and hash alike, when their labels, spans,
    device-text flags and children all are. ``copy`` and ``pickle`` rebuild
    a node from those; nothing is decoded again.
    """
    @property
    def label(self) -> str: ...
    @property
    def span(self) -> tuple[int, int]:
        """Start and exclusive end offsets in the supplied frame."""
        ...
    @property
    def children(self) -> tuple[FieldNode, ...]: ...
    @property
    def device_text(self) -> bool:
        """Whether the label quotes a character string supplied by the device."""
        ...
    def __repr__(self) -> str:
        """A short description, not code: ``<FieldNode 'Invoke ID: 7' 8..9,
        0 children>``. A long label is cut short; no octets are shown."""
        ...
    def __eq__(self, other: object, /) -> bool: ...
    def __hash__(self) -> int: ...

def decode_frame_tree(octets: bytes, link: Literal["bip", "ipv6", "sc", "mstp"]) -> tuple[FieldNode, ...]:
    """Decode ordered link, network and application fields offline. Malformed
    input yields partial fields and diagnostics. A COBS-encoded MS/TP field
    points to the encoded NPDU span.

    link takes the Frame.link tokens, as decode_frame does. Input longer than
    the link's largest frame raises ValueError: 65,535 octets on "bip",
    "ipv6" and "sc", 2,053 on "mstp".

    The password of a DeviceCommunicationControl or ReinitializeDevice
    request is hidden from the labels only. Its node's span still points at
    the password's octets in ``octets`` and in ``Frame.octets``, so mask
    those octets before you log or share a frame. The password's length
    shows through that span and the frame's length fields. An MS/TP frame's
    data CRC field says ``valid`` or ``mismatch``, never its value."""
    ...

def decode_frame(octets: bytes, link: Literal["bip", "ipv6", "sc", "mstp"]) -> FrameSummary:
    """Decode link/NPDU/APDU headers with Rust, without sending traffic.

    link is required, by position or keyword: pass frame.link. It takes the
    Frame.link tokens exactly; "other" (a link the decoder doesn't read) and
    any other text raise ValueError. Malformed octets, or octets of another
    link, return a partial summary with parse_error. Raw input is not
    redacted, and service payloads are not fully validated.
    """
    ...

@final
class FrameIterator:
    """Bounded raw-frame subscription. A full queue drops new arrivals.

    Cancelling a read preserves the next frame and the subscription. Explicit
    close or owner shutdown discards queued frames and wakes pending reads.
    A native delivery admitted before close may still complete its asyncio Future.
    Each subscription is independent and never keeps the owner's socket alive.
    Read from one running event loop; concurrent reads keep arrival order.
    """
    def __aiter__(self) -> FrameIterator: ...
    def __anext__(self) -> Awaitable[Frame]: ...
    def aclose(self) -> Awaitable[None]:
        """Idempotently stop this subscription, without stopping its owner."""
        ...
    @property
    def missed(self) -> int:
        """Frames lost so far, live: dropped by the full queue or lost on the
        way to Python, including any lost after the last frame read, which
        no ``missed_before`` has reported yet. Readable after close."""
        ...

@final
class IAmArrival:
    """One I-Am the owner's link handed it, frozen at arrival (#2612).

    Every I-Am frame received is a record, in arrival order: repeats, and
    two devices claiming one instance at different addresses, included.
    ``link_sender`` is who put the frame on this node's link, in
    ``Frame.peer``'s form; ``link_source`` is the source MAC the stack takes,
    in the address form the calls take on that link (``"ip:port"``,
    ``"bip6:0x0004D2"``, an SC VMAC in colon hex, ``"mstp:5"``; a MAC of
    another length than the link's as ``"0x"`` and hex, #2926). See "I-Am
    arrivals" in docs/python-api.md for who is who on each link. The
    parameters are kept as sent, odd ones included. A record compares,
    hashes, copies and pickles by its fields.

    The tap shows frames before the stack filters them, so a record does
    not prove the discovery table took the I-Am."""
    def __eq__(self, other: object, /) -> bool: ...
    def __hash__(self) -> int: ...
    def __repr__(self) -> str:
        """The instance, ``device_address`` and ``link_sender``."""
        ...
    @property
    def monotonic(self) -> float:
        """Arrival time on ``time.monotonic()``'s clock and origin, as
        ``Frame.monotonic`` (with its Windows note)."""
        ...
    @property
    def timestamp(self) -> float:
        """Arrival time as POSIX seconds from the wall clock, as
        ``Frame.timestamp``."""
        ...
    @property
    def link(self) -> Literal["bip", "ipv6", "sc", "mstp", "other"]:
        """The link, as ``Frame.link``."""
        ...
    @property
    def object_identifier(self) -> ObjectIdentifier:
        """The I-Am's device identifier, of the type it was sent with, as
        ``DiscoveredDevice.object_identifier``; ``.instance`` is the device
        instance."""
        ...
    @property
    def max_apdu_length(self) -> int:
        """Max APDU length accepted, as sent (below 50 included)."""
        ...
    @property
    def segmentation_supported(self) -> Segmentation:
        """Segmentation supported, as sent (a value outside the
        enumeration included)."""
        ...
    @property
    def vendor_id(self) -> int:
        """Vendor identifier, as sent."""
        ...
    @property
    def link_sender(self) -> str:
        """Who put the frame on this node's link, as ``Frame.peer`` writes
        it: the UDP source on B/IP and B/IPv6 (for a Forwarded-NPDU the BBMD
        that forwarded it), ``"primary"`` or ``"failover"`` on SC, the
        source station in decimal on MS/TP."""
        ...
    @property
    def link_source(self) -> str:
        """The source MAC the stack takes for the frame: the origin a
        Forwarded-NPDU carries, else the sender, on B/IP; the source VMAC on
        B/IPv6 (the original source's when forwarded); the originating VMAC
        on SC; the source station on MS/TP. The router when
        ``source_network`` is set: the next hop back, which a node may take
        as that network's router (Clauses 6.5.3, 6.5.4)."""
        ...
    @property
    def original_source(self) -> Optional[str]:
        """The originating node's ``"ip:port"`` or ``"[ip]:port"`` a BBMD
        wrote into a B/IP or B/IPv6 Forwarded-NPDU; None otherwise."""
        ...
    @property
    def forwarded(self) -> bool:
        """True when the frame carried an origin other than its sender: a
        BBMD forwarded it. Never on SC or MS/TP."""
        ...
    @property
    def source_network(self) -> Optional[int]:
        """SNET, when a router relayed the I-Am from another network."""
        ...
    @property
    def source_address(self) -> Optional[bytes]:
        """SADR, the device's MAC on ``source_network``."""
        ...
    @property
    def destination_network(self) -> Optional[int]:
        """DNET carried by the received NPDU."""
        ...
    @property
    def destination_address(self) -> Optional[bytes]:
        """DADR, empty for a network broadcast and absent without a DNET."""
        ...
    @property
    def broadcast(self) -> bool:
        """A link broadcast or a broadcast on a network. False for an MS/TP
        I-Am one station unicast to another, which the bus lets this
        station hear."""
        ...
    @property
    def device_address(self) -> Optional[str]:
        """The device's address as ``BACnetClient.device()`` takes it:
        ``link_source`` for a device on this link, ``"5:0x07"`` for one a
        router relayed. None when those name no one station. The calls that
        take an ``address`` don't take ``"5:0x07"``: for a routed record,
        ``read_property``, ``read_property_multiple``, ``read_range``,
        ``read_log_page``, ``write_property``, ``atomic_read_file`` and
        ``atomic_write_file`` take
        ``RoutedTarget(rec.source_network, rec.source_address,
        router=rec.next_hop_router)``."""
        ...
    @property
    def next_hop_router(self) -> Optional[str]:
        """The router that relayed it, when ``source_network`` is set: its
        ``link_source``."""
        ...
    @property
    def forwarding_bbmd(self) -> Optional[str]:
        """The BBMD that forwarded it, when ``forwarded``: its
        ``link_sender``."""
        ...
    @property
    def missed_before(self) -> int:
        """Frames of any kind this subscription lost just before this
        record, as ``Frame.missed_before``: the tap cannot tell which of
        them held an I-Am. Summed over the records received, plus any lost
        after the last one, it is ``IAmArrivalIterator.missed``. An own echo
        left out is no loss and adds nothing."""
        ...

@final
class IAmArrivalIterator:
    """A bounded subscription to the I-Ams the owner's link hands it,
    with ``FrameIterator``'s semantics: the queue holds frames of every kind
    (``capacity``), a full queue drops new frames, a cancelled read keeps
    the next record, and close or owner shutdown wakes pending reads. It
    never keeps the owner's socket alive. With a subscriber the transport
    copies every frame once, as for ``frames()``; the decode runs where the
    records are read, never on the transport's path."""
    def __aiter__(self) -> IAmArrivalIterator: ...
    def __anext__(self) -> Awaitable[IAmArrival]: ...
    def aclose(self) -> Awaitable[None]:
        """Idempotently stop this subscription, without stopping its owner."""
        ...
    @property
    def missed(self) -> int:
        """Frames of any kind lost so far, live, as ``FrameIterator.missed``.
        Readable after close."""
        ...
    @property
    def malformed(self) -> int:
        """Inbound I-Am frames read so far that made no record: parameters
        that don't decode, or an SC message naming no originating VMAC.
        ``frames()`` and ``decode_frame`` show who sent one and why it
        failed. A frame whose headers don't decode is not counted: it is not
        known to hold an I-Am. Readable after close."""
        ...
    @property
    def own_echoes(self) -> int:
        """The owner's own I-Ams come back to it, read so far and left out:
        on a ``BipEndpoint`` and on the client its ``client()`` returns,
        those from the endpoint's own address naming its own device
        instance, whether its broadcast returned or a BBMD sent it back.
        Always 0 on a standalone ``BACnetClient``, which sends no I-Am and
        leaves nothing out. Readable after close."""
        ...

@final
class BACnetClient:
    """Async BACnet client for reading/writing properties on remote devices.

    Supports BACnet/IP (``"bip"``), BACnet/IPv6 (``"ipv6"``),
    BACnet/SC (``"sc"``), and BACnet MS/TP (``"mstp"``) transports, and a
    ``BACnetRouter``'s own application port (``"router"``, #2071).

    For SC, sc_ca_cert, sc_client_cert, and sc_client_key must be nonempty
    paths; omission, None, or empty strings raise ValueError at construction.
    Their None defaults preserve non-SC use and positional layout only.
    Async entry loads the explicit site CA and operational cert/key, each file
    read up to 1 MiB; invalid TLS configuration, a larger file included, raises
    RuntimeError before dialing. No system-root or
    unauthenticated-client fallback is available.

    SC also requires keyword-only sc_device_uuid: exactly 16 bytes, not all zero,
    copied at construction. Missing, None, wrong length, or all-zero values
    raise ValueError after credential-presence validation, before file/network I/O.
    Provision before deployment and durably reuse the same UUID for the device's
    lifetime. No generation, persistence, change detection, or version/variant
    enforcement is provided. Non-SC transports ignore this option.

    Keyword-only reconnect=None preserves the default without automatic
    redial. Supply ScReconnect for SC retries with the same loaded TLS policy,
    VMAC, UUID and heartbeat settings. Other transports reject this option.

    stop() and context exit refuse new work, drain outstanding native operations
    and join teardown. Cancelling the close Future leaves shutdown running;
    await stop() again to join it. Drain duration depends on outstanding requests.
    Entry is exclusive; entering an already running or closing client fails.

    ``await endpoint.client()`` on a ``BipEndpoint``, ``ScEndpoint`` or
    ``MstpEndpoint`` gives a client of this class on the endpoint's link
    (#2617), with every call, on the endpoint's one address. Its endpoint
    starts it: ``async with`` only enters it, and once stopped it stays
    stopped (ask the endpoint for another). Its ``stop()`` ends the client
    role alone.

    Cancelling a confirmed call (a task cancelled, ``asyncio.wait_for``
    running out) gives its request up and keeps the request's invoke ID out
    of use for one APDU timeout (#3037), even if its frame never went out.
    The client's pool of invoke IDs serves every device: 256, or 192 for a
    client beside an endpoint's server. Cancelling faster than about that
    pool per APDU timeout uses it up, and the next request then fails at
    once with a ``BacnetError`` saying the invoke IDs are exhausted: at the
    default 6 s, from about 30 to 40 cancels a second, as with
    ``asyncio.wait_for(read, 1.0)`` at 37 or more at once over devices that
    don't answer. A request left to its own timeout keeps its ID longer
    still, through its retries, but a timeout around each call never frees
    an ID sooner than one APDU timeout after the cancel: to get more
    requests through, set the APDU timeout (``apdu_timeout_ms``, or an
    endpoint's request settings) to what the devices need. Holding IDs per
    device instead is #3051.

    Usage::

        async with BACnetClient() as client:
            await client.who_is()
            devices = await client.discovered_devices()
            value = await client.read_property("192.168.1.100:47808", oid, pid)
            print(value.tag, value.value)

        # MS/TP peer address is a station MAC string ("7" or "mstp:7")
        async with BACnetClient(transport="mstp", serial_port="/dev/ttyUSB0", mstp_mac=3) as client:
            value = await client.read_property("7", oid, pid)

        # A B/IPv6 peer is named by its VMAC: "bip6:1234" for device 1234,
        # "bip6:0x40ABCD" for any VMAC. resolve_vmac finds it from "[ip]:port".
        # ipv6_device_instance gives the client a stable VMAC of its own.
        async with BACnetClient(transport="ipv6", port=0, ipv6_device_instance=4321) as client:
            vmac = await client.resolve_vmac("[2001:db8::10]:47808")
            value = await client.read_property(vmac, oid, pid)

    Every ``address`` takes ``"ip:port"`` (B/IP), ``"bip6:<device
    instance>"`` or ``"bip6:0x<6 hex digits>"`` (a B/IPv6 VMAC, ipv6 only),
    colon hex such as ``"01:02:03:04:05:06"`` (SC, or ``"00:04:d2"`` for a
    VMAC), or an MS/TP station. ``"[ip]:port"`` raises ValueError: use
    ``resolve_vmac``. So does a ``bip6:`` address on any other transport.

    For B/IP, ``interface`` accepts an IPv4 literal or the exact OS interface
    name (the adapter friendly name on Windows), resolved once, at
    construction, to one usable IPv4 address; ``broadcast_address`` is not
    derived from it. See "Selecting an interface" in docs/python-api.md.
    """

    def __new__(
        cls,
        interface: str = "0.0.0.0",
        port: int = 0xBAC0,
        broadcast_address: str = "255.255.255.255",
        apdu_timeout_ms: int = 6000,
        transport: str = "bip",
        sc_hub: Optional[str] = None,
        sc_vmac: Optional[bytes] = None,
        sc_ca_cert: Optional[str] = None,
        sc_client_cert: Optional[str] = None,
        sc_client_key: Optional[str] = None,
        sc_heartbeat_interval_ms: Optional[int] = None,
        sc_heartbeat_timeout_ms: Optional[int] = None,
        ipv6_interface: Optional[str] = None,
        *,
        serial_port: Optional[str] = None,
        mstp_baud: int = 38400,
        mstp_mac: int = 1,
        mstp_max_master: int = 127,
        mstp_max_info_frames: int = 1,
        mstp_extended_frames: bool = False,
        mstp_echo: bool = False,
        mstp_echo_grace_ms: Optional[int] = None,
        mstp_transmit_latency_pad_ms: Optional[int] = None,
        mstp_usage_timeout_ms: Optional[int] = None,
        mstp_reply_timeout_ms: Optional[int] = None,
        sc_device_uuid: Optional[bytes | bytearray] = None,
        share_port_by_address: bool = False,
        share_wildcard_port: bool = False,
        min_request_interval_ms: int = 0,
        ipv6_device_instance: Optional[int] = None,
        bbmd: Optional[Bbmd] = None,
        foreign_device: Optional[ForeignDevice] = None,
        multicast: Optional[Multicast] = None,
        reconnect: Optional[ScReconnect] = None,
        sc_npdu_per_origin_limit: int | None = None,
        sc_failover_hub: str | None = None,
        sc_connect_timeout_ms: int | None = None,
        sc_key_exchange: ScKeyExchangePolicy | None = None,
        sc_peer_chain_limit: int | None = None,
        sc_hub_name_check: ScHubNameCheck | None = None,
        sc_hub_key_pins: Sequence[str] | None = None,
        sc_authentication: ScAuthenticationPolicy | None = None,
        sc_control_rate_limit: tuple[int, int] | None = None,
        router: Optional[BACnetRouter] = None,
        write_policy: Optional[WritePolicy] = None,
        resolve_scope: Literal["local", "global"] | int | None = None,
        accept_complex_ack_for_simple_services: bool = False,
        watch_lifetime_ms: int = 300000,
        watch_poll_interval_ms: int = 10000,
        watch_subscribe: bool = True,
    ) -> BACnetClient:
        """``watch_lifetime_ms`` (default 300000), ``watch_poll_interval_ms``
        (default 10000) and ``watch_subscribe`` (default True): what a
        ``Device.watch`` takes unless it names its own ``lifetime_ms``,
        ``poll_interval_ms`` or ``subscribe`` (#2603). Watches with equal
        settings share their subscriptions. Both timers are ints of
        milliseconds, like every other timer here (#2930). A lifetime is
        1000 to 28800000 ms (eight hours, the longest every device must
        take) in whole seconds, since a subscription's lifetime is a count
        of seconds; a poll interval is 1000 to 3600000 ms. Neither takes 0:
        a subscription always lapses, and a poll interval of 0 would poll
        the device without a pause. ``watch_subscribe=False`` polls every
        point. Another value raises ValueError, another type TypeError.

        ``write_policy`` (default None, which is ``WritePolicy()``): the
        priorities ``Device.write`` and ``relinquish`` may use. The default
        refuses 1, 2, 5 and 6 with ``BacnetWriteDeniedError``, sending
        nothing; ``WritePolicy().allow_priorities([...])`` allows some of
        them too (#2561). ``write_property`` and the other typed calls
        don't look at it. Anything but a ``WritePolicy`` raises TypeError.

        ``resolve_scope`` (default None, which is ``"local"``): where a
        ``device()`` handle made from a bare instance (``1234``) sends its
        one Who-Is when no address claims the instance (#2561): this
        network alone, ``"global"`` for every network, or a network number
        from 1 to 65534. A target that names its network (``"5:1234"``)
        asks there whatever this says. On ``transport="router"``, which is
        on each of the router's networks, ``"local"`` asks every one of
        them (#2601). Another name or number raises ValueError, another
        type TypeError.

        ``accept_complex_ack_for_simple_services`` (default False): a device
        that acknowledges a request whose service takes a Simple-ACK, such
        as ``write_property``, with a Complex-ACK fails the request with
        ``BacnetError`` (#2721), since whether it carried the request out is
        unknown. Set it True only for a device found in the field that
        answers so, whose Complex-ACK this client then takes as the success
        it means. A Simple-ACK where an answer must carry data, such as a
        ``read_property``'s, stays an error either way.

        ``transport="router"`` with ``router`` (a ``BACnetRouter`` built
        with ``application=True``): run the client alone on the router's own
        application port (#2071), with the router's address on each network
        as its own; ``BACnetNode.router`` runs a Device there too (#3191).
        Entry takes the port from the running router, which has one per
        start: before the router starts entry raises BacnetStateError, and
        once a client or a node has taken the port RuntimeError, until the
        router is restarted. Requests go out through the router's table, so
        name each device by its network: discover it, then use the
        ``_from_device`` / ``_to_device`` methods. The local scope is each
        of the router's networks (#2601). A send to an ``ip:port`` names no
        one of them and raises BacnetError. Once the router closes,
        each request fails at once with BacnetStateError (state
        ``"closed"``), with nothing sent; stop the client as usual.
        ``router`` without ``transport="router"``, or the reverse, raises
        ValueError.

        ``sc_failover_hub`` (SC only, needs ``reconnect``, else
        ValueError): a second hub's ``wss://`` URL, dialled with the same TLS
        settings when the primary can't be reached; the client keeps trying
        the primary and returns to it. ``sc_connect_timeout_ms`` (SC only, at
        least 1, default 10000) bounds each hub dial and Connect-Request.
        Follow the link with ``connection_events()`` and
        ``connection_status()`` (#1829).

        ``sc_key_exchange`` (#2871, SC only, else ValueError): the TLS
        key-exchange policy of every hub dial, an ``ScKeyExchangePolicy``
        name; any other value raises ValueError. None, the default, is
        ``"prefer-hybrid"``. Read what a connection negotiated from
        ``(await client.sc_peer_info()).tls``. A dial this policy refuses
        raises ``BacnetTransportError`` with ``sc_key_exchange_failure`` set.

        ``sc_authentication`` (#2872, SC only, else ValueError): the TLS
        authentication policy of every hub dial, an
        ``ScAuthenticationPolicy`` name; any other value raises ValueError.
        None, the default, is ``"any-supported"``. ``"ml-dsa-required"``
        needs ``sc_key_exchange="hybrid-required"`` (ValueError otherwise)
        and ML-DSA-65 or ML-DSA-87 files for ``sc_ca_cert``,
        ``sc_client_cert`` and ``sc_client_key``; a file of another kind is
        refused when the connection is set up, before any dial. A dial the
        policy refuses raises ``BacnetTransportError`` whose message names
        both policies and what to check. Read the policy a connection ran
        under from ``(await client.sc_peer_info()).authentication_policy``.

        ``sc_peer_chain_limit`` (#2891, SC only, else ValueError): how many
        certificates the hub may present, its own included. None, the
        default, is 4; a value outside 1 to 16 raises ValueError, a
        negative one OverflowError. A longer chain is refused before any of
        it is checked, and the dial's ``BacnetTransportError`` names the
        count and the limit, which its ``sc_peer_chain_refusal`` holds
        (#2889). It counts certificates, not bytes.

        ``sc_hub_name_check`` (#2855, SC only, else ValueError):
        ``"required"`` (None, the default) refuses a hub whose certificate
        does not name the host of ``sc_hub`` (or ``sc_failover_hub``);
        ``"off"`` accepts it once the chain, dates and key usage have
        passed, and logs a warning for each connection. Any other value
        raises ValueError. Turned off with no key pin, any holder of a
        certificate from the site CA who can take the hub's address can pose
        as the hub. ``(await client.sc_peer_info()).tls["peer_name"]`` says
        what a connection showed.

        ``sc_hub_key_pins`` (#2855, SC only, else ValueError): up to 8 key
        pins, each ``"spki-sha256:"`` and 64 hex digits, that the hub's key
        must match, in addition to every other check and never instead of
        one. Take a hub's pin from its certificate file: the
        ``spki_sha256`` of its ``inspect_sc_pem_files`` certificate, which
        ``bacnet sc-check`` also prints. A pin that does not parse, a ninth
        or a repeated one raises ValueError. A dial to a hub whose key
        matches none raises ``BacnetTransportError`` naming the key
        presented. Pins apply to hub dials only, never to direct
        connections.

        ``bbmd`` / ``foreign_device`` (at most one, else ValueError): run
        the client as a BBMD (B/IP only), or register it with a BBMD on
        another subnet as a foreign device, so its Who-Is reaches that
        subnet (#938). ``foreign_device`` also applies to
        ``transport="ipv6"`` with a B/IPv6 BBMD, and then needs
        ``ipv6_device_instance`` (#1941). See ``Bbmd`` and
        ``ForeignDevice``.

        ``ipv6_device_instance`` (B/IPv6 only, default None): the device
        instance whose VMAC the client uses (Clause H.7.2), 0 to 4194303, so
        peers know it by a stable VMAC such as ``bip6:0x0010E1``. Give a
        client an instance to get a stable VMAC; without one it picks a
        random VMAC at each start, and that needs a multicast-capable link at
        start, which Linux loopback is not. Another transport, or an instance
        out of range, raises ValueError.

        ``sc_npdu_per_origin_limit`` (SC only, default None): maximum
        queued, unconsumed NPDUs per ingress path and source. None keeps 32;
        explicit values must be 1 through 256. Invalid values or a non-SC
        transport raise ValueError before file or network I/O. Negative or
        unrepresentably large values raise OverflowError. The aggregate
        receive queue remains 256; see ``sc_npdu_drop_counts``.

        ``sc_control_rate_limit`` (SC only, default None): ``(burst,
        per_second)``, the network-layer messages one source may send back to
        back and then each second (#1969). None keeps 256 then 32 a second.
        The burst must be 1 through 4096 and the rate at least 1; invalid
        values or a non-SC transport raise ValueError before file or network
        I/O, and negative values raise OverflowError. A message over its
        source's budget is dropped and counted in ``control_rate_drops``.

        ``mstp_extended_frames`` (MS/TP only, default False): take and send
        extended frames (Types 32 and 33), which carry NPDUs of up to 1497
        octets, so APDUs of up to 1476; without it MS/TP carries 480-octet
        APDUs and counts an extended frame it hears as invalid.

        ``mstp_echo`` (MS/TP only, default False): the adapter returns every
        octet this station sends (a transceiver whose receiver stays on while
        it transmits), so the transport drops that echo rather than take it
        for line traffic. ``mstp_echo_grace_ms`` (default None, 40 ms; needs
        ``mstp_echo=True`` and at least 1, else ValueError at start) is how
        long after a frame its echo may still be arriving. A negative value,
        or one above 4294967295, raises OverflowError when the client is
        built.

        ``mstp_transmit_latency_pad_ms``, ``mstp_usage_timeout_ms`` and
        ``mstp_reply_timeout_ms`` (MS/TP only, default None, the transport's
        own): the time added to a frame's wire time on a port that can't
        report its end (4 ms on Windows, where the port has none, 0 elsewhere;
        at most 15), and T_usage_timeout (20 to 35, default 35) and
        T_reply_timeout (255 to 300, default 300), in milliseconds. A value
        outside those ranges raises ValueError at start, before the port
        opens.

        ``share_port_by_address`` (B/IP only, default False): bind the
        interface address itself, so clients and devices on other addresses
        of this host can share the port. Needs an explicit interface and a
        nonzero port; broadcasts and unicast are still handled in the order
        they arrived.

        ``share_wildcard_port`` (B/IP and B/IPv6 only, default False): share
        an explicitly requested port with other sockets on this host that
        bind it the same way. By default the client claims its port, so a
        second bind of it fails, and ``start()`` raises when another socket
        holds it. With sharing, broadcasts reach every socket on the port,
        but each unicast reaches only one of them; prefer
        ``share_port_by_address`` (B/IP) or separate ports. macOS and the
        BSDs never let two sockets share one address and port this way, so
        there the keyword only lets a stack bound to ``0.0.0.0`` or ``::``
        start beside one bound to a specific address (a B/IPv6 foreign
        device), or the reverse. Another transport raises ValueError.

        ``apdu_timeout_ms`` (default 6000) is how long one attempt of a
        confirmed request waits for its answer: 1 to 4294967295, the range
        a Device can state, else ValueError.

        ``min_request_interval_ms`` (default 0, no pacing; at most
        3,600,000, else ValueError) paces the confirmed requests to each
        destination: each waits until that long after the latest one sent to
        the same destination finished (reply, error or the caller giving up),
        or after it was sent while it is still outstanding, checking again
        when it wakes. Requests waiting together go one at a time, in no
        promised order. Paging a log or polling
        then leaves a slow device room for its other clients; requests to
        different destinations don't wait on each other. Behind a router the
        pause after a reply holds for requests made one after another only
        (#1535).
        """
        ...

    def __aenter__(self) -> Awaitable[BACnetClient]: ...
    def __aexit__(
        self,
        _exc_type: Any = None,
        _exc_val: Any = None,
        _exc_tb: Any = None,
    ) -> Awaitable[None]: ...

    # --- Property operations ---

    def read_property(
        self,
        address: str | RoutedTarget,
        object_id: ObjectIdentifier,
        property_id: PropertyIdentifier,
        array_index: Optional[int] = None,
    ) -> Awaitable[PropertyValue]:
        """Read a single property from a remote device.

        ACK object/property/index must match. Device/Network Port instance 4194303
        requests accept a same-type concrete ACK. Malformed/mismatched ACKs raise
        BacnetError; this method returns the property value, not ACK metadata,
        shaped as ``PropertyValue`` describes for read results.
        ``address`` is a ``str`` on the local link, or a ``RoutedTarget`` for
        a station behind a router (#2617), as ``RoutedTarget`` describes.
        """
        ...

    def write_property(
        self,
        address: str | RoutedTarget,
        object_id: ObjectIdentifier,
        property_id: PropertyIdentifier,
        value: PropertyValue,
        priority: Optional[int] = None,
        array_index: Optional[int] = None,
    ) -> Awaitable[None]:
        """Write a single property on a remote device.

        Priority is None or 1..16. Invalid u8 priorities raise ValueError
        synchronously; integers outside u8 raise OverflowError. The client's
        ``write_policy`` doesn't apply: this is the low-level write.
        ``address`` is a ``str`` on the local link, or a ``RoutedTarget`` for
        a station behind a router (#2617), as ``RoutedTarget`` describes.
        """
        ...

    # --- Priorities (#2561) ---

    @property
    def write_policy(self) -> WritePolicy:
        """The priorities ``Device.write`` and ``relinquish`` may use, as
        ``write_policy=`` set them."""
        ...

    @property
    def resolve_scope(self) -> Literal["local", "global"] | int:
        """Where a ``device()`` handle made from a bare instance asks for
        it, as ``resolve_scope=`` set it."""
        ...

    @property
    def watch_lifetime_ms(self) -> int:
        """The COV lifetime of a ``Device.watch`` that names none, in
        milliseconds, as ``watch_lifetime_ms=`` set it."""
        ...

    @property
    def watch_poll_interval_ms(self) -> int:
        """The poll interval of a ``Device.watch`` that names none, in
        milliseconds, as ``watch_poll_interval_ms=`` set it."""
        ...

    @property
    def watch_subscribe(self) -> bool:
        """Whether a ``Device.watch`` that doesn't say subscribes its points
        for COV (False: polls them), as ``watch_subscribe=`` set it."""
        ...

    def device(
        self,
        target: str | int | Discovered | DiscoveredDevice | tuple[int, bytes],
    ) -> Awaitable[Device]:
        """A handle on one device, whose methods are the high-level calls:
        ``read``, ``read_many``, ``read_object``, ``write``,
        ``preview_write``, ``relinquish``, ``priority_array``, ``objects``
        and ``summary`` (#2561).

        ``target`` names the device in the target grammar, not in the
        ``address`` forms the typed calls take. Most addresses read the
        same in both: ``"ip:port"``, six hex octets, the ``bip6:`` forms and
        ``"mstp:N"``. Two don't. **A bare ``"5"`` is device instance 5 here,
        not MS/TP station 5: write ``"mstp:5"``.** And colon-separated hex
        of another length than six octets, which ``address`` takes as a
        MAC, is no address here: it is refused (ValueError), or, for two
        decimal parts such as ``"10:20"``, read as instance 20 on network
        10. The forms:

        - an address pins the handle there and sends nothing for a station
          on this network: ``"192.168.1.10"`` or ``"192.168.1.10:47808"``,
          ``"mstp:5"``, ``"bip6:0x0004D2"``, an SC VMAC as six hex octets,
          a routed station as ``"2:0x05"`` (network 2, MAC 05; a MAC that
          is one station though it looks like a broadcast, ARCNET's
          station 255 or a gateway's two-octet station, takes the suffix
          ``":one-station"``, as ``"5:0xFF:one-station"``), or a
          ``(network, mac)`` pair such as a lookup error's candidate. A
          routed station with no learned router is asked directly
          first;
        - an instance, ``1234`` (an int or text) or ``"2:1234"`` on network
          2, gives a handle that follows the instance, placed only where a
          device confirmed it to the client's own question (#2824). Unless
          a row added with ``add_device`` claims it, one Who-Is for it goes
          first (where ``resolve_scope`` says for a bare instance, this
          network alone by default, and to the network named otherwise),
          its answers given half a second on this network and 3 seconds
          beyond it or with a routed claim, or up to 3 seconds when nothing
          claims it; then each address claiming it is asked which device
          answers there: one read of its Device object (a claim that
          doesn't answer holds it for the client's timeout and retries,
          about 24 seconds at the defaults). A placement so costs about
          half a second on this network. While a handle follows the
          instance a new one joins it; once the last is dropped the next is
          placed again. A place given so is provisional for 3 seconds:
          another address claiming the instance by then makes the next
          handle or write ask again, also a write that is waiting for its
          turn at the device. An I-Am confirms nothing, as anyone can send
          one;
        - a ``discover()`` row or a ``DiscoveredDevice`` pins the handle to
          its address, knowing its instance.

        A wrong type raises TypeError and text the grammar refuses
        ValueError, when the call is made. On await: an address the
        client's link can't reach raises ValueError, as does a local
        address on ``transport="router"``; an instance no address claims
        and none answered for, or a routed address with no router known,
        ``BacnetLookupError``, and so does an instance whose one claim's
        device didn't answer as it, asked (its ``at`` the address asked),
        one placed while handles follow it elsewhere (``candidate`` the
        address that confirmed it), one settled with the discovery table
        full, and a routed address the full table holds no row for, as that
        row would name its router (#3248; a local address needs none);
        an instance two or more addresses claim, when none confirms it or
        two or more might be it, ``BacnetAmbiguousDeviceError``, whose
        ``candidates`` are each a target."""
        ...

    def read_property_multiple(
        self,
        address: str | RoutedTarget,
        specs: list[
            tuple[ObjectIdentifier, list[tuple[PropertyIdentifier, Optional[int]]]]
        ],
    ) -> Awaitable[list[ReadAccessResult]]:
        """Read multiple properties from a remote device (ReadPropertyMultiple).

        ``specs`` is a list of ``(object_id, [(property_id, array_index), ...])`` tuples.
        Returns ordered object/result dictionaries. Empty request/property lists
        are rejected; this standalone profile still permits property selectors.
        ``address`` is a ``str`` on the local link, or a ``RoutedTarget``
        (#2617).
        """
        ...

    def write_property_multiple(
        self,
        address: str | RoutedTarget,
        specs: list[
            tuple[
                ObjectIdentifier,
                list[tuple[PropertyIdentifier, PropertyValue, Optional[int], Optional[int]]],
            ]
        ],
    ) -> Awaitable[None]:
        """Write multiple properties on a remote device (WritePropertyMultiple).

        Pass a local address string or a routed station, with an explicit or learned next hop.
        ``specs`` is ``[(object_id, [(property_id, value, priority, array_index), ...]), ...]``.
        Empty request/property lists, ALL/REQUIRED/OPTIONAL targets and u8
        priorities outside 1..16 raise ValueError synchronously for the whole
        request. Priorities outside u8 raise OverflowError. None, index zero,
        proprietary properties, NULL and empty list values remain allowed.
        A device error raises BacnetProtocolError with
        first_failed_write_attempt set from its WritePropertyMultiple-Error.
        """
        ...

    # --- Multi-device batch operations ---

    def read_property_from_devices(
        self,
        requests: list[
            tuple[int, ObjectIdentifier, PropertyIdentifier, Optional[int]]
        ],
        max_concurrent: Optional[int] = None,
    ) -> Awaitable[list[_DeviceReadBatchResult]]:
        """Read a property from multiple discovered devices concurrently.

        ``requests`` is ``[(device_instance, object_id, property_id, array_index), ...]``.
        ``max_concurrent`` must be positive and fit the native usize; None uses 32.
        Zero raises ValueError synchronously; out-of-range integers raise OverflowError.
        Returns an asyncio Future, accepted by await or asyncio.ensure_future,
        not a coroutine for asyncio.create_task. Results are returned in completion
        order; request_index is the zero-based
        input occurrence, including identical duplicates. Errors are BacnetError
        instances with their protocol attributes. Python construction failures
        raise from the whole call; cancellation returns no partial list, and
        each request it cancels once open holds its invoke ID, up to
        ``max_concurrent`` of them (see the class notes on cancelling).
        Returns ``[{"request_index": int, "device_instance": int, "value": PropertyValue | None, "error": BacnetError | None}, ...]``.
        """
        ...

    def read_property_multiple_from_devices(
        self,
        requests: list[
            tuple[
                int,
                list[
                    tuple[ObjectIdentifier, list[tuple[PropertyIdentifier, Optional[int]]]]
                ],
            ]
        ],
        max_concurrent: Optional[int] = None,
    ) -> Awaitable[list[_DeviceRpmBatchResult]]:
        """Read multiple properties from multiple devices concurrently (RPM batch).

        ``max_concurrent`` must be positive and fit the native usize; None uses 32.
        Zero raises ValueError synchronously; out-of-range integers raise OverflowError.
        Returns an asyncio Future, accepted by await or asyncio.ensure_future,
        not a coroutine for asyncio.create_task. Results are returned in completion
        order; request_index is the zero-based
        input occurrence, including identical duplicates. Errors are BacnetError
        instances with their protocol attributes. Python construction failures
        raise from the whole call; cancellation returns no partial list, and
        each request it cancels once open holds its invoke ID, up to
        ``max_concurrent`` of them (see the class notes on cancelling).
        Returns ``[{"request_index": int, "device_instance": int, "results": list[ReadAccessResult] | None, "error": BacnetError | None}, ...]``.
        """
        ...

    def write_property_to_devices(
        self,
        requests: list[
            tuple[int, ObjectIdentifier, PropertyIdentifier, PropertyValue, Optional[int], Optional[int]]
        ],
        max_concurrent: Optional[int] = None,
    ) -> Awaitable[list[_DeviceWriteBatchResult]]:
        """Write a property to multiple devices concurrently.

        Every priority must be None or 1..16; invalid u8 priorities raise
        ValueError synchronously before any batch dispatch. Integers outside
        u8 raise OverflowError.

        ``requests`` is ``[(device_instance, object_id, property_id, value, priority, array_index), ...]``.
        ``max_concurrent`` must be positive and fit the native usize; None uses 32.
        Zero raises ValueError synchronously; out-of-range integers raise OverflowError.
        Returns an asyncio Future, accepted by await or asyncio.ensure_future,
        not a coroutine for asyncio.create_task. Results are returned in completion
        order; request_index is the zero-based
        input occurrence, including identical duplicates. Errors are BacnetError
        instances with their protocol attributes. Python construction failures
        raise from the whole call; cancellation returns no partial list, and
        each request it cancels once open holds its invoke ID, up to
        ``max_concurrent`` of them (see the class notes on cancelling).
        Returns ``[{"request_index": int, "device_instance": int, "error": BacnetError | None}, ...]``.
        """
        ...

    # --- Discovery ---

    def who_is(
        self,
        *,
        low: Optional[int] = None,
        high: Optional[int] = None,
        scope: Literal["local", "global"] | int | str | RoutedTarget = "local",
    ) -> Awaitable[None]:
        """Send a Who-Is request. Responses are collected asynchronously;
        use ``discovered_devices()`` to retrieve them.

        ``scope`` says where the broadcast goes (#2560): ``"local"``, the
        default, is this network alone, which no router passes on;
        ``"global"`` is every network, which on a large routed site every
        device answers; a number from 1 to 65534 is that remote network,
        through its router; and any other text is one station's address in
        the forms ``device()`` takes (``"192.168.1.10"``, ``"mstp:5"``),
        asked by unicast (#2561). A ``RoutedTarget`` selects one station by
        its network and MAC. Its explicit or learned next hop receives the
        request by unicast. When the next hop is unknown, the local link
        carries the station-addressed request by broadcast. Another
        number, or text that names a device instance or a routed target,
        raises ``ValueError``, and another type ``TypeError``, before
        anything is sent; a station the client's link can't reach raises
        ``ValueError`` on await. A client on ``transport="router"`` is on
        each of the router's networks, so ``"local"`` sends one Who-Is to
        each, which the router delivers there and passes no further, and
        the devices answer as routed devices on their networks (#2601); a
        station's address names no one of those networks and raises
        ``ValueError``, where a ``RoutedTarget`` names its network.

        Give ``low`` and ``high`` together or not at all, each from
        0 to 4194303: one alone, ``low`` above ``high``, or a limit
        past 4194303 raises ``ValueError`` before anything is sent.
        """
        ...

    def discover(
        self,
        *,
        scope: Literal["local", "global"] | int | str | RoutedTarget = "local",
        low: Optional[int] = None,
        high: Optional[int] = None,
        wait: float = 3.0,
    ) -> Awaitable[list[Discovered]]:
        """Find devices: one Who-Is, then the devices that answered it
        within ``wait`` seconds, one ``Discovered`` an address (#2561).
        Only this call's answers: a device the client heard earlier that
        stays quiet now isn't listed (``discovered_devices()`` is the whole
        table). Each row is a ``device()`` target, and its ``duplicate``
        says when another address claims the same instance.

        The Who-Is goes where ``scope`` says, as for ``who_is()``: this
        network alone unless it names every network (``"global"``), one
        remote network by its number, or one station by its local address
        or ``RoutedTarget``. A directed result matches that station's address.

        Give ``low`` and ``high`` together or not at all, each from 0 to
        4194303, to ask only those instances: one alone, ``low`` above
        ``high``, or a limit past 4194303 raises ``ValueError`` before
        anything is sent, as does a ``wait`` outside 0 to 3600 seconds.
        """
        ...

    def who_has_by_id(
        self,
        object_id: ObjectIdentifier,
        *,
        low: Optional[int] = None,
        high: Optional[int] = None,
        scope: Literal["local", "global"] | int | str = "local",
    ) -> Awaitable[None]:
        """Send a Who-Has by object identifier. Answers come through
        ``i_have_events()``.

        ``scope`` says where it goes, as for ``who_is()`` (#2596):
        ``"local"``, the default, is this network alone, which no router
        passes on; ``"global"`` is every network, where every device that
        hears it searches its objects; a number from 1 to 65534 is that
        remote network, through its router; any other text is one station's
        address, asked by unicast (#2561). Another number, or text that
        names a device instance or a routed target, raises ``ValueError``,
        and another type ``TypeError``, before anything is sent. A client on
        ``transport="router"`` is on each of the router's networks:
        ``"local"`` asks every one of them (#2601), and a station's address,
        which names no one of them, raises ``ValueError``.

        Give ``low`` and ``high`` together or not at all, each from
        0 to 4194303: one alone, ``low`` above ``high``, or a limit
        past 4194303 raises ``ValueError`` before anything is sent.
        """
        ...

    def who_has_by_name(
        self,
        name: str,
        *,
        low: Optional[int] = None,
        high: Optional[int] = None,
        scope: Literal["local", "global"] | int | str = "local",
    ) -> Awaitable[None]:
        """Send a Who-Has by object name, compared exactly. The limits and
        ``scope`` follow ``who_has_by_id()``'s rules: this network alone
        unless ``scope`` names every network (``"global"``) or one remote
        network by its number.
        """
        ...

    def who_has_replies(
        self,
        object: ObjectIdentifier | str,
        *,
        low: Optional[int] = None,
        high: Optional[int] = None,
        wait: float = 3.0,
        scope: Literal["local", "global"] | int | str = "local",
    ) -> Awaitable[list[IHave]]:
        """Send a Who-Has for ``object`` (an identifier, or a name) and
        collect the I-Haves that answer it from that scope for
        ``wait`` seconds: one per device, object and station (a station's copy
        through a router on this client's own network is its local answer),
        in arrival order; an empty list when none answer. An I-Have heard
        from elsewhere during the wait is not an answer, and collection stops
        at 4096 answers, so a list of exactly that many may have been cut
        short. The limits and ``scope``
        follow ``who_has_by_id()``'s rules (#1850, #2596): with the default
        scope an empty list says only that nothing on this network has the
        object. ``wait`` is 0 to 3600 seconds (``ValueError`` otherwise). It
        holds the started client for the whole wait, so ``stop()`` waits up
        to ``wait`` seconds for it."""
        ...

    def i_have_events(self) -> Awaitable[IHaveIterator]:
        """Follow every I-Have the client receives from now on, an answer to
        its own Who-Has or not (#1850). RuntimeError before start and after
        stop."""
        ...

    def discover_routers(
        self, network: Optional[int] = None, *, router: str | bytes | None = None,
        wait: float = 3.0,
    ) -> Awaitable[list[DiscoveredRouter]]:
        """Broadcast a Who-Is-Router-To-Network for ``network`` (or every
        network) and collect the routers that answer for ``wait`` seconds, one
        per router MAC in the order first heard; for a ``network``, only the
        routers listing it. An empty list when none answer.

        With ``router``, the router's address on the local link (``bytes``
        such as a ``DiscoveredRouter``'s ``mac``, or address text as for
        ``routing_table``), the question goes to that router alone and only
        its own answers count. A router asked about a network it does not
        know may ask further before it answers. An IPv6 socket address can
        need VMAC resolution before the wait. The router answers with a
        local broadcast, so a B/IP router on another IP subnet is heard only
        when a BBMD forwards its answer here, as a peer or by foreign-device
        registration: with no BBMD, an empty list is the expected result. A
        ``router`` that names no one
        station (empty, a broadcast or group address) raises ValueError, as
        ``routing_table`` does, and sends nothing.

        ``network`` 0 or 65535 raises BacnetError (#1850). ``wait`` is 0 to
        3600 seconds (``ValueError`` otherwise). It holds the started client
        through resolution, sending and collection. ``stop()`` waits for the
        call to finish or be cancelled."""
        ...

    def routing_table(
        self, router: str | bytes | RoutedTarget, *, wait: float = 3.0, quiet: float = 0.5,
        total: float = 10.0, max_entries: int = 4096,
    ) -> Awaitable[RoutingTable]:
        """Read the routing table of a local or routed station (#2612). The call sends
        one Initialize-Routing-Table with a port count of zero, which only
        asks; no argument can make it an update.

        For a local router, pass its MAC as ``bytes`` or a string in the
        binding's address forms (``"ip:port"``, ``"bip6:N"``, hex octets, an
        MS/TP station). For a remote router, pass a RoutedTarget. An empty,
        broadcast or group link address raises ValueError.

        A long table comes as several acknowledgements with nothing to mark
        the last, so the call returns once ``quiet`` seconds pass after the
        last acknowledgement from the router (other traffic does not restart
        it), at ``total`` seconds from the send, or at ``max_entries``
        entries (at least 1); the last two set ``truncated`` on the result,
        which covers those bounds only. A quiet end does not prove the table
        whole: on MS/TP, acknowledgements after the first wait for the
        router's token, so use a larger ``quiet`` on a slow trunk. A late
        acknowledgement of an earlier query to the same router can be
        counted by the next one (nothing pairs answers with questions), so
        leave a gap between repeated queries; entries are reported as
        received, not deduplicated.

        An empty table, or an older router's acknowledgement with no data,
        is a ``RoutingTable`` with no entries. A router that sends nothing
        within ``wait`` seconds raises BacnetTimeoutError: one that ignores
        the message looks the same as one that is absent (on B/IP, so does
        one that answers from another address or port), and neither is an
        empty table. A Reject-Message-To-Network from the router before any
        acknowledgement raises BacnetNetworkRejectError; rejects with
        reasons 1, 2 and 4 are ignored for local queries. Each bound is 0 to
        3600 seconds and ``wait`` may not exceed ``total`` (ValueError
        otherwise). A client stopped mid-call raises RuntimeError. A link
        that fails mid-call, ending the client's receive side with no stop,
        raises BacnetError, and so does a call made after that failure. A link
        that can't send the query for its own state or kind, such as a
        BACnet/SC link not connected to its hub, or a router-application
        client's link, which carries APDUs only, raises what that send's
        error raises (BacnetStateError with state ``"not_connected"`` for
        the first, BacnetError for the second), not ValueError. A
        RoutedTarget selects the remote router, using its explicit or cached
        next hop. Without either, one router-discovery window of up to
        ``wait`` seconds must identify a single local next hop for its network.
        Zero or multiple next hops, or a discovery overrun, raise BacnetError.
        Replies must carry the remote station's source network and address and
        arrive through the selected hop. An older router that answers a table
        query only on its own link never answers this client: the call raises
        BacnetTimeoutError, whose text for a routed query says so. A router
        that refuses table queries from other networks (a hardened hosted
        router with no authorizer, or a host that refuses the query class)
        drops a routed query silently, and the call raises BacnetTimeoutError
        too.
        A reject for the requested DNET that comes through the next hop
        before the first ack ends a routed query, whether the hop sent it or
        relayed it from a router further on (reason 4, message too long, is
        ignored: the query is too short to draw it). A simultaneous request through that path can
        produce the same reject because network messages have no invoke ID.
        One query runs at a time per client; a second call waits for
        the first. It holds the started client for the whole wait, so
        ``stop()`` waits for it."""
        ...

    def configure_routed_path_max_npdu(
        self, router: str | bytes, network: int, max_npdu: int,
    ) -> Awaitable[None]:
        """Set the size limit, in NPDU octets, of the routed path through
        ``router`` to ``network``, replacing any limit set or learned before
        (#2667). Requests to stations on that network through that router are
        sized to it, and segmented or refused as any request too large for
        its path is.

        ``router`` is the router's address on the local link, as
        ``routing_table`` takes it: ``bytes`` such as a ``DiscoveredRouter``'s
        ``mac``, or a string in the binding's address forms (a B/IPv6 socket
        address is first asked its VMAC). ``network`` is 1 to 65534. A limit
        under 228 is taken, for an older router that carries less than the
        standard asks; one that could carry no request at all (under 66 on
        B/IP, 61 on MS/TP) raises ValueError, as do a bad router or network.
        An ``int`` outside 0 to 65535 raises OverflowError, and a ``bool``
        for ``network`` or ``max_npdu`` TypeError.

        The change applies at once (#2683): it doesn't wait for a request on
        the path. A request waiting its turn there goes out sized to the new
        limit; one already sent keeps its size. Nothing goes through the
        path. RuntimeError before start and after stop."""
        ...

    def clear_routed_path_limit(self, router: str | bytes, network: int) -> Awaitable[None]:
        """Put the routed path through ``router`` to ``network`` back on the
        default, 228 octets, dropping the limit set or learned for it
        (#2667). Takes ``router`` and ``network`` as
        ``configure_routed_path_max_npdu`` does and applies at once too.
        Nothing goes through the path. RuntimeError before start and after
        stop."""
        ...

    def routed_path_limits(self) -> Awaitable[list[RoutedPathLimit]]:
        """Every routed path that holds more than the default, by router and
        then network (#2667): a limit set by hand, one learned from a
        router's too-long reject, or a dropped below-minimum reject
        (``below_minimum_reject_seen``). A path held only by that mark may be
        dropped when the client's table of 256 paths is full. Sends nothing.
        RuntimeError before start and after stop."""
        ...

    def too_long_reject_drops(self) -> Awaitable[int]:
        """How many too-long rejects (Reject-Message-To-Network, reason 4) the
        client dropped since start, on every path, because they could answer
        a larger frame of an earlier request (#2651). These clear by
        themselves. RuntimeError before start and after stop."""
        ...

    def below_minimum_reject_drops(self) -> Awaitable[int]:
        """How many too-long rejects the client dropped since start, on every
        path, because the request they landed on sent nothing above 228 NPDU
        octets (#2665). A rise can mean a router that carries less than that:
        its requests end by timeout until ``configure_routed_path_max_npdu``
        sets the path's limit; ``routed_path_limits()`` marks the paths.
        RuntimeError before start and after stop."""
        ...

    def off_path_answer_drops(self) -> Awaitable[int]:
        """How many answers for a device's open request the client dropped
        since start because they came by another path than the request took
        (#2831): from another station than a routed request's router, or
        relayed with this network's own number as SNET for a request sent
        straight to the device. A rise means a station is answering for
        other devices. RuntimeError before start and after stop."""
        ...

    def network_number_disagreements(self) -> Awaitable[int]:
        """How many windows of answers to the client's What-Is-Network-Number
        decided nothing since start because the answers disagreed or may
        have (#2826), so it kept the number it held: they named two numbers,
        agreed on a network the client reaches through a router that a
        router on its link answered it routes to, or an answer may have been
        lost. A rise means stations on the link claim different numbers for
        it, or controls come faster than the client takes them. Always zero for an endpoint's client, whose endpoint
        holds the number. RuntimeError before start and after stop."""
        ...

    def network_reports(self) -> Awaitable[NetworkReportIterator]:
        """Follow the I-Am-Router-To-Network, Network-Number-Is,
        Reject-Message-To-Network and Initialize-Routing-Table-Ack (query
        answers, #2612) messages the client receives from now on (#1850).
        RuntimeError before start and after stop."""
        ...

    def frames(self, capacity: int = 1024) -> Awaitable[FrameIterator]:
        """Observe the raw frames this client's own transport sends and
        receives from now on (B/IP, B/IPv6, SC or MS/TP), ``capacity``
        frames queued at most (1 to 65536, else ValueError). RuntimeError
        before start and after stop; a router application client
        (``transport="router"``) has no link of its own and raises
        ValueError. Stop ends the iterator; a restart needs a new one."""
        ...

    def i_am_arrivals(self, capacity: int = 1024) -> Awaitable[IAmArrivalIterator]:
        """Follow every I-Am this client's own transport receives from now
        on (B/IP, B/IPv6, SC or MS/TP), one ``IAmArrival`` each (#2612),
        from a tap queue of ``capacity`` frames of every kind (1 to 65536,
        else ValueError). A standalone client sends no I-Am, so nothing is
        left out: an I-Am from its own address (another node using it, or
        one a NAT site reuses) is a record. A client an endpoint's
        ``client()`` returns follows the endpoint's rule, and is how
        ``ScEndpoint`` and ``MstpEndpoint`` give arrivals. RuntimeError before start and after stop;
        a router application client raises ValueError. Stop ends the
        iterator."""
        ...

    def discovered_devices(self) -> Awaitable[list[DiscoveredDevice]]:
        """Return all devices discovered so far, one per address: a device
        instance two addresses claim is listed for each (#2560)."""
        ...

    def get_device(self, instance: int) -> Awaitable[Optional[DiscoveredDevice]]:
        """Look up a discovered device by instance number: None when no
        address claims it, ``BacnetAmbiguousDeviceError`` when two or more
        do."""
        ...

    def clear_devices(self) -> Awaitable[None]:
        """Clear the discovered device table."""
        ...

    def resolve_vmac(self, address: str) -> Awaitable[str]:
        """Find the VMAC of the B/IPv6 node at ``address``, given as
        ``"[ip]:port"``, and return it as ``"bip6:0x0004D2"``, the form the
        other methods take.

        A B/IPv6 node is addressed by its VMAC, not its IPv6 address (Clause
        U.1.3). This asks the node with a Virtual-Address-Resolution sent by
        unicast, up to three times a second apart (Clause U.5), unless the
        client already knows which VMAC is at that address. A link-local
        address may carry its interface as a numeric zone
        (``"[fe80::1%3]:47808"``).

        Needs a started client with ``transport="ipv6"``, else RuntimeError.
        Any other address form raises ValueError. Raises BacnetTransportError
        (errno ETIMEDOUT) when nothing answers within three seconds, or when
        the node refuses.
        """
        ...

    def who_am_i(
        self,
        vendor_id: int,
        model_name: str,
        serial_number: str,
    ) -> Awaitable[None]:
        """Broadcast a Who-Am-I request announcing this device's identity.

        The three arguments should match the sender's Device object properties
        (``vendor_id`` is 0-65535). Raises ``ValueError`` if a string cannot be
        encoded, or ``OverflowError`` for a ``vendor_id`` that doesn't fit.
        """
        ...

    # --- Time synchronization ---

    def time_synchronization(
        self,
        address: str,
        date: tuple[int, int, int, int],
        time: tuple[int, int, int, int],
    ) -> Awaitable[None]:
        """Send a TimeSynchronization request (unconfirmed).

        ``date`` is ``(year, month, day, day_of_week)``; ``time`` is
        ``(hour, minute, second, hundredths)``. The request sets a clock, so
        both must be specific: a real day with the full year (1900..2154),
        month 1..12, day 1..31 and ``day_of_week`` that day's own weekday
        (1 = Monday), and every time field in range. A field that is
        ``UNSPECIFIED`` (255) or a pattern value (an odd month, the last
        day) raises ValueError before anything is sent.
        """
        ...

    def utc_time_synchronization(
        self,
        address: str,
        date: tuple[int, int, int, int],
        time: tuple[int, int, int, int],
    ) -> Awaitable[None]:
        """Send a UTCTimeSynchronization request (unconfirmed); arguments as
        for ``time_synchronization``."""
        ...

    # --- Auto-routing (by device instance) ---

    def read_property_from_device(
        self,
        device_instance: int,
        object_id: ObjectIdentifier,
        property_id: PropertyIdentifier,
        array_index: Optional[int] = None,
    ) -> Awaitable[PropertyValue]:
        """Read a property from a device by instance number (auto-routing).

        Like every ``_from_device`` and ``_to_device`` method, it raises
        ``BacnetAmbiguousDeviceError`` before sending anything when two or
        more addresses claim the instance.
        """
        ...

    def read_property_multiple_from_device(
        self,
        device_instance: int,
        specs: list[
            tuple[ObjectIdentifier, list[tuple[PropertyIdentifier, Optional[int]]]]
        ],
    ) -> Awaitable[Any]:
        """Read multiple properties from a device by instance number (auto-routing)."""
        ...

    def write_property_to_device(
        self,
        device_instance: int,
        object_id: ObjectIdentifier,
        property_id: PropertyIdentifier,
        value: PropertyValue,
        priority: Optional[int] = None,
        array_index: Optional[int] = None,
    ) -> Awaitable[None]:
        """Write a property on a device by instance number (auto-routing).

        Priority is None or 1..16. Invalid u8 priorities raise ValueError
        synchronously before lookup; integers outside u8 raise OverflowError.
        """
        ...

    def write_property_multiple_to_device(
        self,
        device_instance: int,
        specs: list[
            tuple[
                ObjectIdentifier,
                list[tuple[PropertyIdentifier, PropertyValue, Optional[int], Optional[int]]],
            ]
        ],
    ) -> Awaitable[None]:
        """Write multiple properties to a device by instance number (auto-routing).

        Same whole-request validation as write_property_multiple, synchronously
        before discovery or dispatch: nonempty request/property lists, no special
        selectors, priority None or 1..16. Invalid u8 priorities/structure raise
        ValueError; priorities outside u8 raise OverflowError.
        """
        ...

    def export_223_experimental(
        self, device_instance: int, *, types: Optional[list[ObjectType]] = None
    ) -> Awaitable[Inventory223Experimental]:
        """Read a device's objects for the experimental Standard 223 export
        (#2436): its summary, its Object_List, then the objects of the
        selected types a few a request. ``to_turtle()`` on the result writes
        the Turtle.

        The device is looked up in the discovery table, as the
        ``_from_device`` methods look it up. ``types`` narrows the objects read
        (analog, binary and multi-state inputs, outputs and values, and
        integer values; all ten by default). Another type or an empty list
        raises ValueError before anything is sent.

        A device that doesn't answer the summary read, or a failed read of the
        Object_List, raises the usual error; so does a device that can't send
        the list whole, is read element by element, and fails an element; a
        note on that exception names the element. A device that goes silent
        while its objects are read gives an inventory with ``stopped`` set and
        the objects read before it. ``stop()``, and leaving ``async with``,
        wait for a running export to finish.
        """
        ...

    def add_device(
        self, device_instance: int, address: str
    ) -> Awaitable[None]:
        """Add a device to the discovery table manually (useful when address is known without WhoIs).

        The table holds one device per address: adding an instance at an
        address that holds another replaces it, so ``get_device()`` no longer
        finds the instance that was there (#2560). A row added so is the
        application's own word: ``device(instance)`` places a handle there
        without a Who-Is or a question to the device (#2824), so add only an
        address known to be the device's.

        Raises BacnetError and changes nothing when the table is full, at
        4,096 addresses, and holds no row for ``address`` (#3248); an
        address it holds is refreshed. Room comes back as rows age out, or
        with ``clear_devices()``. A call to the device needs no row: pass
        its address.
        """
        ...

    # --- COV subscriptions ---

    def subscribe_cov(
        self,
        address: str | RoutedTarget,
        subscriber_process_identifier: int,
        monitored_object_identifier: ObjectIdentifier,
        confirmed: bool,
        lifetime: Optional[int] = None,
    ) -> Awaitable[None]:
        """Subscribe to Change-of-Value notifications for an object.

        lifetime=None or 0 is indefinite; positive values are seconds.
        Use unsubscribe_cov for cancellation. confirmed always supplies the mode.
        ``address`` is a ``str`` on the local link, or a ``RoutedTarget`` for
        a station behind a router (#2588), as ``RoutedTarget`` describes. A
        routed device notifies back through its router, so its notifications
        have ``source_network`` and ``source_address`` set to the station's
        network and MAC.
        """
        ...

    def unsubscribe_cov(
        self,
        address: str | RoutedTarget,
        subscriber_process_identifier: int,
        monitored_object_identifier: ObjectIdentifier,
    ) -> Awaitable[None]:
        """Cancel a COV subscription.

        ``address`` is a ``str`` or a ``RoutedTarget``, as for
        ``subscribe_cov``. The device finds the subscription by the address
        the request came from and the process and object, so name the target
        the subscription named: the same ``RoutedTarget``, or the same
        ``str``. The same device reached another way, such as by its own
        ``ip:port`` after a routed subscription, answers with success and
        keeps the subscription.
        """
        ...

    def subscribe_cov_property(
        self,
        address: str | RoutedTarget,
        subscriber_process_identifier: int,
        monitored_object_identifier: ObjectIdentifier,
        property_identifier: PropertyIdentifier,
        confirmed: bool,
        lifetime: int,
        array_index: Optional[int] = None,
        cov_increment: Optional[float] = None,
    ) -> Awaitable[None]:
        """Subscribe to Change-of-Value notifications for one property of an
        object (SubscribeCOVProperty, #2588).

        ``address`` is a ``str`` or a ``RoutedTarget``, as for
        ``subscribe_cov``. ``lifetime`` is required, 1 or more seconds: such
        a subscription can't be indefinite, so 0 raises ValueError before
        anything is sent; renew by subscribing again before it runs out.
        ``array_index`` names one element of an array property;
        ``cov_increment`` overrides the object's own increment for a numeric
        property. Notifications arrive on ``cov_notifications()``. Give each
        subscription a process identifier of its own: an object subscription
        and a property subscription on one object with one identifier send
        notifications that can't be told apart.
        """
        ...

    def unsubscribe_cov_property(
        self,
        address: str | RoutedTarget,
        subscriber_process_identifier: int,
        monitored_object_identifier: ObjectIdentifier,
        property_identifier: PropertyIdentifier,
        array_index: Optional[int] = None,
    ) -> Awaitable[None]:
        """Cancel a single-property COV subscription.

        Name the target, process, object, property and array index the
        subscription named: the device finds it by those and the address
        the request came from, as for ``unsubscribe_cov``.
        """
        ...

    def subscribe_cov_property_multiple(
        self,
        address: str | RoutedTarget,
        subscriber_process_identifier: int,
        specs: list[
            tuple[
                ObjectIdentifier,
                list[tuple[PropertyIdentifier, Optional[int], Optional[float], bool]],
            ]
        ],
        issue_confirmed_notifications: bool,
        max_notification_delay: Optional[int] = None,
        lifetime: Optional[int] = None,
    ) -> Awaitable[None]:
        """Subscribe to COV notifications for multiple properties on multiple objects.

        ``address`` is a ``str`` or a ``RoutedTarget``, as for
        ``subscribe_cov`` (#2588). The notifications such a subscription
        brings arrive on ``cov_notifications()`` as ``CovNotificationMultiple``
        objects.
        ``specs`` is ``[(object_id, [(property_id, array_index, cov_increment, timestamped), ...]), ...]``.
        ``issue_confirmed_notifications`` is required, including for cancellation requests.
        For subscriptions and re-subscriptions, ``lifetime`` and ``max_notification_delay`` are both required.
        For whole-context cancellations, pass an empty ``specs`` list and omit both fields.
        Complete timing and nested-reference validation raises ``ValueError`` synchronously,
        before an awaitable, address parsing, client-state access or I/O. Each supplied
        object needs references; ALL/REQUIRED/OPTIONAL selectors are prohibited and the
        cumulative reference limit is 10,000. Empty outer lists remain encodable with
        valid finite timing, without claiming bundled-server empty-context support.
        A device error about one COV reference raises BacnetProtocolError with
        first_failed_subscription set; a general failure leaves it None.
        """
        ...

    def cov_notifications(self) -> Awaitable[CovNotificationIterator]:
        """Get an async iterator for incoming COV notifications of both kinds:
        ``CovNotification`` (one object) and ``CovNotificationMultiple``
        (several objects, from ``subscribe_cov_property_multiple``). The client
        acknowledges a confirmed one of either kind whether or not it knows the
        subscription; match one by its ``subscriber_process_identifier`` and
        source.
        An unsubscribed sender's broadcast can bring a
        ``CovNotificationMultiple`` too, so check ``kind`` (or use
        ``isinstance``) before reading a ``CovNotification``'s fields. A
        confirmed notification that comes in segments is reassembled, then
        acknowledged and yielded once (#2646), and a confirmed notification
        sent again, its answer lost, is published again.
        """
        ...

    # --- Object management ---

    def delete_object(
        self, address: str, object_id: ObjectIdentifier
    ) -> Awaitable[None]:
        """Delete an object on a remote device (DeleteObject service)."""
        ...

    def create_object(
        self,
        address: str,
        object_specifier: Union[ObjectType, ObjectIdentifier],
        initial_values: Optional[
            list[tuple[PropertyIdentifier, PropertyValue, Optional[int], Optional[int]]]
        ] = None,
    ) -> Awaitable[ObjectIdentifier]:
        """Create an object on a remote device (CreateObject service).

        ``object_specifier`` is an ``ObjectType`` (server assigns instance) or
        ``ObjectIdentifier`` (specific instance). ``initial_values`` is
        ``[(property_id, value, priority, array_index), ...]``.
        Returns the created object's identifier from the CreateObject-ACK; an
        acknowledgment that doesn't decode raises BacnetError (the device may
        still have created the object). A device error raises
        BacnetProtocolError with first_failed_element_number set when the
        device answers with a CreateObject-Error.
        """
        ...

    # --- Device management ---

    def device_communication_control(
        self,
        address: str,
        enable_disable: EnableDisable,
        time_duration: Optional[int] = None,
        password: Optional[str] = None,
    ) -> Awaitable[None]:
        """Send DeviceCommunicationControl to a remote device.

        Raises ValueError, before anything is sent, for a password over 20
        characters or an empty one (pass None to send no password).
        """
        ...

    def reinitialize_device(
        self,
        address: str,
        reinitialized_state: ReinitializedState,
        password: Optional[str] = None,
    ) -> Awaitable[None]:
        """Send ReinitializeDevice to a remote device.

        Raises ValueError, before anything is sent, for a password over 20
        characters or an empty one (pass None to send no password).
        """
        ...

    # --- Alarms and events ---

    def acknowledge_alarm(
        self,
        address: str,
        acknowledging_process_identifier: int,
        event_object_identifier: ObjectIdentifier,
        event_state_acknowledged: EventState,
        timestamp: BACnetTimeStamp,
        acknowledgment_source: str,
        time_of_acknowledgment: BACnetTimeStamp,
    ) -> Awaitable[None]:
        """Acknowledge an alarm with exact caller-supplied BACnetTimeStamp values.

        ``timestamp`` must echo the original event notification timestamp;
        ``time_of_acknowledgment`` is selected by the caller.
        """
        ...

    def get_event_information(
        self,
        address: str,
        last_received_object_identifier: Optional[ObjectIdentifier] = None,
    ) -> Awaitable[dict[str, Any]]:
        """Get event information from a remote device: one GetEventInformation answer, decoded.

        Returns ``{"summaries": [...], "more_events": bool}``. Each summary is
        ``{"object_id": ObjectIdentifier, "event_state": EventState,
        "acknowledged_transitions": BitString, "event_timestamps":
        [BACnetTimeStamp, BACnetTimeStamp, BACnetTimeStamp], "notify_type":
        NotifyType, "event_enable": BitString, "event_priorities": [int, int,
        int]}``: the bit strings name ``TO_OFFNORMAL``, ``TO_FAULT`` and
        ``TO_NORMAL``, and the timestamps and priorities are in that order.
        While ``more_events`` is true, call again with the last summary's
        ``object_id`` as ``last_received_object_identifier``.
        """
        ...

    def get_alarm_summary(self, address: str) -> Awaitable[list[dict[str, Any]]]:
        """Get alarm summary from a remote device.

        Returns ``[{"object_id": ObjectIdentifier, "alarm_state": EventState,
        "acknowledged_transitions": BitString}, ...]``, the bit string naming
        ``TO_OFFNORMAL``, ``TO_FAULT`` and ``TO_NORMAL``.
        """
        ...

    def get_enrollment_summary(
        self,
        address: str,
        acknowledgment_filter: AcknowledgmentFilter = ...,
        event_state_filter: Optional[EnrollmentSummaryEventStateFilter] = None,
        event_type_filter: Optional[EventType] = None,
        min_priority: Optional[int] = None,
        max_priority: Optional[int] = None,
        notification_class_filter: Optional[int] = None,
    ) -> Awaitable[list[dict[str, Any]]]:
        """Get enrollment summary from a remote device.

        Returns ``[{"object_id": ObjectIdentifier, "event_type": EventType,
        "event_state": EventState, "priority": int,
        "notification_class": Optional[int]}, ...]``.
        """
        ...

    # --- Range operations ---

    def read_range(
        self,
        address: str | RoutedTarget,
        object_id: ObjectIdentifier,
        property_id: PropertyIdentifier,
        array_index: Optional[int] = None,
        range_type: Optional[Literal["position", "sequence", "time"]] = None,
        reference_index: Optional[int] = None,
        reference_seq: Optional[int] = None,
        count: Optional[int] = None,
        *,
        reference_time: ReferenceTime | None = None,
        validation: Literal["strict", "lenient"] = "strict",
    ) -> Awaitable[ReadRangeResult]:
        """Read a range of items from a list or log object.

        ``range_type`` is ``"position"``, ``"sequence"``, ``"time"`` or
        ``None`` (all-items). ``"time"`` reads the ``count`` items newer than
        ``reference_time`` (older, for a negative count): a naive
        ``datetime.datetime`` in the device's local time, or a
        ``((year, month, day, day_of_week), (hour, minute, second,
        hundredths))`` pair; an aware datetime raises ValueError, since the
        device's zone isn't known here (#1533). Invalid selectors, array index
        zero, missing or zero counts and a time that isn't specific raise
        ValueError before I/O; a count outside INTEGER16 (-32768..=32767)
        raises OverflowError before address parsing or I/O (#1360).
        Position/sequence reference zero is valid; omitted references default
        to zero.

        ``validation="strict"`` refuses an answer that breaks a ReadRange rule
        with BacnetReadRangeViolationError, whose ``rule`` names it;
        ``"lenient"`` keeps it and lists the rules in ``violations`` (#1531).
        Decode a log's records with ``decode_log_records``.
        ``address`` is a ``str`` on the local link, or a ``RoutedTarget`` for
        a station behind a router (#2617), as ``RoutedTarget`` describes.
        """
        ...

    def read_log_page(
        self,
        address: str | RoutedTarget,
        object_id: ObjectIdentifier,
        cursor: LogCursor = None,
        page_size: int = 100,
    ) -> Awaitable[LogPage]:
        """Read one page of a log's Log_Buffer from ``cursor`` (#1530).

        ``cursor`` is ``None`` or ``"oldest"`` (the oldest record, found from
        Record_Count and Total_Record_Count), ``("sequence", n)``,
        ``("position", n)`` or ``("time", reference_time)``; lists work
        too, so a checkpoint survives JSON. Loop on ``page["next"]`` until
        ``page["done"]``, then keep ``next`` as the checkpoint. One request
        is outstanding at a time. A first record past the one asked for sets
        ``gap``; when the log drops the record asked for, the read starts
        over from the oldest. A page answered from before the one asked for,
        or none where the counts say records are, raises
        BacnetLogNotAdvancingError: such a device's sequence numbers are
        inconsistent, so read it from ``("position", 1)``. ``wrapped`` marks
        a page that reached the top of the sequence range. A page whose
        records don't decode raises BacnetError, dropping the records before
        the failing one; an answer that breaks a rule the reader can't
        tolerate, such as an echo that doesn't match, raises
        BacnetReadRangeViolationError. A non-log object or a ``page_size``
        outside 1..=32767 raises ValueError before I/O. ``address`` is a
        ``str`` on the local link, or a ``RoutedTarget`` (#2617); every
        request of a page, the count reads included, goes there.
        """
        ...

    # --- File operations ---

    def atomic_read_file(
        self,
        address: str | RoutedTarget,
        file_identifier: ObjectIdentifier,
        access_method: str,
        start_position: int = 0,
        requested_octet_count: int = 0,
        start_record: int = 0,
        requested_record_count: int = 0,
    ) -> Awaitable[AtomicReadFileResult]:
        """Read from a file object. ``access_method`` is ``"stream"`` or ``"record"``.
        Returns the decoded acknowledgment: ``access_method``, ``end_of_file``,
        then ``start_position`` and ``data`` for stream access, or
        ``start_record``, ``record_count`` and ``records`` for record access.
        An acknowledgment in the other access method, or with more octets or
        records than requested, raises BacnetError. ``address`` is a ``str``
        on the local link, or a ``RoutedTarget`` for a station behind a
        router (#2613), as ``RoutedTarget`` describes: the answer, segmented
        or not, and a reject, error or abort come back as from a local read."""
        ...

    def atomic_write_file(
        self,
        address: str | RoutedTarget,
        file_identifier: ObjectIdentifier,
        access_method: str,
        start_position: int = 0,
        file_data: bytes = ...,
        start_record: int = 0,
        record_count: int = 0,
        file_record_data: Optional[list[bytes]] = None,
    ) -> Awaitable[AtomicWriteFileResult]:
        """Write to a file object. ``access_method`` is ``"stream"`` or ``"record"``.
        Returns the decoded acknowledgment: ``access_method``, then
        ``start_position`` for stream access or ``start_record`` for record
        access, where the device says the write took place. An
        acknowledgment in the other access method raises BacnetError.
        ``address`` is a ``str`` or a ``RoutedTarget``, as for
        ``atomic_read_file`` (#2613). ``file_data`` defaults to no octets."""
        ...

    # --- List manipulation ---

    def add_list_element(
        self,
        address: str,
        object_id: ObjectIdentifier,
        property_id: PropertyIdentifier,
        list_of_elements: bytes,
        array_index: Optional[int] = None,
    ) -> Awaitable[None]:
        """Add elements to a list property (AddListElement service).
        Requires nonempty, completely framed element bytes and a nonzero optional
        index. Invalid framing/index zero raises ValueError synchronously before
        client access; indexes outside u32 raise OverflowError. Empty-valued,
        constructed/context/vendor elements are retained without remote datatype
        validation. Shared limits: 1 MiB per tag, 32 context levels including the
        service wrapper; application Boolean has no payload bytes. A device
        error raises BacnetProtocolError with first_failed_element_number set
        when the device answers with a ChangeList-Error.
        """
        ...

    def remove_list_element(
        self,
        address: str,
        object_id: ObjectIdentifier,
        property_id: PropertyIdentifier,
        list_of_elements: bytes,
        array_index: Optional[int] = None,
    ) -> Awaitable[None]:
        """Remove elements from a list property (RemoveListElement service).
        Requires nonempty, completely framed element bytes and a nonzero optional
        index. Invalid framing/index zero raises ValueError synchronously before
        client access; indexes outside u32 raise OverflowError. Empty-valued,
        constructed/context/vendor elements are retained without remote datatype
        validation. Shared limits: 1 MiB per tag, 32 context levels including the
        service wrapper; application Boolean has no payload bytes. A device
        error raises BacnetProtocolError with first_failed_element_number set
        when the device answers with a ChangeList-Error.
        """
        ...

    # --- Private transfer ---

    def confirmed_private_transfer(
        self,
        address: str,
        vendor_id: int,
        service_number: int,
        service_parameters: Optional[bytes] = None,
    ) -> Awaitable[dict[str, Any]]:
        """Send a ConfirmedPrivateTransfer request.

        Returns ``{"vendor_id": int, "service_number": int, "result_block": bytes | None}``.
        A device error raises BacnetProtocolError with vendor_id,
        service_number and error_parameters set from its
        ConfirmedPrivateTransfer-Error. An ACK that is malformed, cut short
        or has octets after its last member raises BacnetError.
        """
        ...

    def unconfirmed_private_transfer(
        self,
        address: str,
        vendor_id: int,
        service_number: int,
        service_parameters: Optional[bytes] = None,
    ) -> Awaitable[None]:
        """Send an UnconfirmedPrivateTransfer request."""
        ...

    # --- Text messaging ---

    def confirmed_text_message(
        self,
        address: str,
        source_device: ObjectIdentifier,
        message_priority: MessagePriority,
        message: str,
        message_class_type: Optional[str] = None,
        message_class_value: Optional[Any] = None,
    ) -> Awaitable[None]:
        """Send a ConfirmedTextMessage.

        ``message_class_type`` is ``"numeric"`` or ``"text"`` (or ``None`` for no class).
        """
        ...

    def unconfirmed_text_message(
        self,
        address: str,
        source_device: ObjectIdentifier,
        message_priority: MessagePriority,
        message: str,
        message_class_type: Optional[str] = None,
        message_class_value: Optional[Any] = None,
    ) -> Awaitable[None]:
        """Send an UnconfirmedTextMessage."""
        ...

    # --- Life safety ---

    def life_safety_operation(
        self,
        address: str,
        requesting_process_identifier: int,
        requesting_source: str,
        operation: LifeSafetyOperation,
        object_identifier: Optional[ObjectIdentifier] = None,
    ) -> Awaitable[None]:
        """Send a LifeSafetyOperation request."""
        ...

    # --- WriteGroup ---

    def write_group(
        self,
        address: Optional[str],
        group_number: int,
        write_priority: int,
        change_list: list[tuple[int, Optional[int], Union[PropertyValue, bytes, bytearray]]],
        inhibit_delay: Optional[bool] = None,
        *,
        network: Optional[int] = None,
    ) -> Awaitable[None]:
        """Send a WriteGroup request (unconfirmed).

        With an ``address`` the request goes to that one device. With
        ``address=None`` it is broadcast: on the local network, or with
        ``network`` on that remote network (1-65534), or on every network when
        ``network`` is 65535. Give ``network`` only with ``address=None``.

        ``group_number`` is 1-4294967295 (group 0 is reserved) and
        ``write_priority`` is 1-16. ``change_list`` is a non-empty list of
        ``(channel, override_priority_or_none, value)`` tuples, where
        ``channel`` is a channel number 0-65535, the override priority is 1-16 or
        ``None``, and ``value`` is a ``PropertyValue``, which is encoded for you,
        or a ``bytes`` or ``bytearray`` holding one encoded BACnetChannelValue.
        Either way the value must be one BACnetChannelValue: a single
        application-tagged primitive (``PropertyValue.real(72.0)``), or a
        context-0 lighting command, context-1 xy colour or context-2 colour
        command (as ``bytes``, or the same octets in
        ``PropertyValue.application_data``), with no wrapper tag. Raises
        ``ValueError`` for anything else, a list for one, ``TypeError`` for a
        value of another type (a list of ints included), and ``OverflowError``
        for integers that don't fit.
        """
        ...

    # --- Virtual terminal ---

    def vt_open(
        self,
        address: str,
        vt_class: VTClass,
        local_vt_session_identifier: int,
    ) -> Awaitable[int]:
        """Open a virtual terminal session. Returns the remote session identifier.

        ``local_vt_session_identifier`` (0-255) is the caller's own number for
        the session, which the peer quotes when it sends data back.
        """
        ...

    def vt_close(self, address: str, session_ids: list[int]) -> Awaitable[None]:
        """Close one or more virtual terminal sessions.

        ``session_ids`` must not be empty and each identifier is 0-255. Raises
        ``ValueError`` for an empty list, or ``OverflowError`` for an integer that
        doesn't fit, before anything is sent. A device error that lists the
        sessions it could not close raises BacnetProtocolError with
        vt_session_identifiers set.
        """
        ...

    def vt_data(
        self,
        address: str,
        session_id: int,
        data: bytes,
        data_flag: bool,
    ) -> Awaitable[dict[str, Any]]:
        """Send data over a virtual terminal session.

        ``data_flag`` is the sequence flag that alternates on each new request
        for a session; it is sent as an Unsigned 0 or 1.

        Returns ``{"all_new_data_accepted": bool, "accepted_octet_count": int | None}``;
        the count is an ``int`` only when ``all_new_data_accepted`` is ``False``.
        """
        ...

    # --- Audit ---

    def confirmed_audit_notification_typed(
        self,
        address: str,
        request: AuditNotificationRequestInput,
    ) -> Awaitable[None]:
        """Send a validated mapping through the native confirmed Audit helper."""
        ...

    def unconfirmed_audit_notification_typed(
        self,
        address: str,
        request: AuditNotificationRequestInput,
    ) -> Awaitable[None]:
        """Send a validated mapping through the native unconfirmed Audit helper."""
        ...

    def audit_log_query_typed(
        self,
        address: str,
        request: AuditLogQueryRequestInput,
    ) -> Awaitable[AuditLogQueryAck]:
        """Send a typed Audit Log query and return a canonical decoded mapping."""
        ...

    def confirmed_audit_notification(
        self, address: str, service_data: bytes
    ) -> Awaitable[None]:
        """Send a pre-encoded Clause 21 ConfirmedAuditNotification payload.

        This is a raw escape hatch; the bundled server does not execute the
        service.
        """
        ...

    def unconfirmed_audit_notification(
        self, address: str, service_data: bytes
    ) -> Awaitable[None]:
        """Send a pre-encoded Clause 21 UnconfirmedAuditNotification payload.

        This is a raw escape hatch; the bundled server does not execute the
        service.
        """
        ...

    def audit_log_query(
        self,
        address: str,
        service_data: bytes,
    ) -> Awaitable[bytes]:
        """Send a pre-encoded Clause 21 AuditLogQuery payload.

        This raw escape hatch returns the peer's response payload. The bundled
        server does not execute the service.
        """
        ...

    # --- Lifecycle ---

    def sc_npdu_drop_counts(self) -> Awaitable[ScNpduDropCounts]:
        """Copy SC ingress counters; requires a started SC owner.

        Available while disconnected. Each call returns an independent dictionary;
        a new transport starts fresh counters. No network I/O is performed.
        """
        ...

    def sc_peer_info(self) -> Awaitable[ScPeerInfo | None]:
        """Observe the accepted active SC Hub without I/O; None while disconnected.
        RuntimeError for non-SC, stopped or closing clients. Historical results
        own data only. Observation time is not certificate validation time.
        """
        ...

    # --- BBMD management (Annex J, #1841) ---
    # Each sends one BVLC request to the B/IP ``address`` (``"ip"`` or
    # ``"ip:port"``) and waits up to three seconds. A NAK raises
    # BacnetBvlcNakError (with ``result_code``), no reply BacnetTimeoutError,
    # a reply of the wrong kind BacnetBvlcUnexpectedResponseError. A non-B/IP
    # client raises BacnetError; a bad address ValueError, before any I/O.

    def read_bdt(self, address: str) -> Awaitable[list[tuple[str, str]]]:
        """Read the Broadcast Distribution Table of the BBMD at ``address``
        (``"ip"`` or ``"ip:port"``) as ``("ip:port", "mask")`` rows. A NAK
        raises BacnetBvlcNakError with its ``result_code`` (0x0020 from a
        node that is no BBMD), no answer within 3 seconds
        BacnetTimeoutError, and a bad address ValueError before I/O. The same
        read beside one still running is refused; a cancelled read gives its
        request up, so the same read can start again at once. On a node's
        client, a read that the node's ``close()`` cuts off raises
        BacnetStateError (``not_running``)."""
        ...

    def write_bdt(self, address: str, entries: Sequence[str | tuple[str, str]]) -> Awaitable[None]:
        """Ask a BBMD to take ``entries`` (rows as ``Bbmd(bdt=)`` takes them)
        as its BDT: the BVLC Write-Broadcast-Distribution-Table, the path
        for an older BBMD. A BBMD that follows the 2020 standard refuses with
        0x0010; write its Network Port's BBMD_Broadcast_Distribution_Table
        with ``PropertyValue.bdt(rows)`` instead (#2710)."""
        ...

    def read_fdt(self, address: str) -> Awaitable[list[FdtEntry]]:
        """Read the Foreign Device Table of the BBMD at ``address``, with
        the errors of ``read_bdt``, whose cancelled reads also free their
        request at once."""
        ...

    def delete_fdt_entry(self, address: str, entry: str) -> Awaitable[None]:
        """Ask a BBMD to delete the foreign device at ``entry``
        (``"ip:port"``) from its FDT; a refusal is 0x0050."""
        ...

    def register_foreign_device_bvlc(self, address: str, ttl: int) -> Awaitable[None]:
        """Register once as a foreign device for ``ttl`` seconds (0 to
        65535); a refusal is 0x0030. Nothing is renewed and broadcasts don't
        go through the BBMD: ``foreign_device=`` does that."""
        ...

    def connection_events(self) -> Awaitable[ScEventIterator]:
        """Subscribe to the SC hub-connector events (#1829). The first call
        after a start gets the events since the client was built, starting
        with the first ``connected`` (#1908); if that first call comes long
        after the start, its first events may be old ones from the build. A
        later call is a late subscriber and gets the events from that call
        on. A slow reader never holds up the connector: see
        ``ScEventIterator.missed``.
        RuntimeError for a stopped or non-SC client."""
        ...

    def connection_status(self) -> Awaitable[ScLinkStatus]:
        """Snapshot the SC hub link without I/O (#1829). RuntimeError for a
        stopped or non-SC client."""
        ...

    def foreign_registration(
        self,
    ) -> Awaitable[Union[ForeignRegistrationStatus, Bip6ForeignRegistrationStatus]]:
        """How the foreign-device registration is going (#938), a refusal
        included. Sends nothing. Outside ``foreign_device=`` only manual
        registrations show. A ``transport="ipv6"`` client returns a
        ``Bip6ForeignRegistrationStatus`` (#2365). RuntimeError before start
        and after stop; a client on another transport raises BacnetError."""
        ...

    def stop(self) -> Awaitable[None]:
        """Refuse new work, drain operations, and join native teardown.

        Cancelling this Future leaves shutdown running; call stop() again to
        join it. Drain duration depends on existing requests. Errors retain
        closing state for another stop attempt.
        """
        ...


# ---------------------------------------------------------------------------
# Server
# ---------------------------------------------------------------------------

@type_check_only
class CovCounters(TypedDict):
    """COV telemetry, zero at each start; fields are sampled one by one, not atomically."""
    subscriptions_active: int
    subscriptions_created: int
    subscriptions_rejected_quota: int
    subscriptions_rejected_capacity: int
    subscriptions_rejected_indefinite: int
    subscriptions_cancelled: int
    subscriptions_purged: int
    notifications_sent: int
    notifications_confirmed: int
    notifications_unconfirmed: int
    notification_bytes_sent: int
    notifications_throttled_fanout: int
    notifications_throttled_peer: int
    timed_changes_dropped: int
    untimed_references_oversized: int

@type_check_only
class CovPolicy(TypedDict, total=False):
    """BACnetServer(cov_policy=...) COV limits, checked at construction; omitted keys keep their defaults."""
    max_subscriptions_global: int
    max_subscriptions_per_peer: int
    reserved_capacity: int
    reserved_peers: list[bytes]
    reserved_recipients: list[tuple[int | None, bytes]]
    allow_indefinite_subscriptions: bool
    max_indefinite_per_peer: int
    max_notifications_per_event: int
    max_notification_bytes_per_event: int
    max_confirmed_in_flight_per_peer: int

@type_check_only
class TimeSyncPolicy(TypedDict, total=False):
    """BACnetServer(time_sync_policy=...) inbound clock limits, checked at construction; omitted keys keep their defaults."""
    enabled: bool
    source_restriction: list[tuple[int | None, bytes]] | None
    max_step_ms: int | None
    per_source_rate: tuple[float, int] | None
    global_rate: tuple[float, int] | None
    coalesce_window_ms: int
    global_coalesce_window_ms: int
    max_sources: int

# BACnetServer(password_throttle=...): the throttle on wrong DCC and
# ReinitializeDevice passwords (#2915), checked at construction; omitted keys
# keep their defaults. ``per_source`` and ``global`` are
# ``(capacity, refill_interval_ms)`` token buckets: capacity 1 to 65535,
# interval 1 to 86400000 ms. Each wrong or missing password spends a token
# from its source's bucket and from the global one; while either is empty,
# the source's requests get PASSWORD_FAILURE whatever the password, the
# right one included. Defaults: 5 per source, one back a
# minute; 50 across the server, one back every 6 s. ``max_sources`` (1 to
# 65536, default 256) caps the table of sources; a new source past it
# replaces the one whose last wrong password is oldest. A source is the
# routed requester when a router relayed the request, else the link
# address. The throttle is always on, and applies only to a service with a
# configured password. The global bucket is there because source addresses
# can be forged; the price is that while an attacker keeps it empty, the
# operator's right password is refused too. Likewise, forging one operator's
# address keeps that operator out with a wrong password per refill interval.
# Declared in this form because ``global`` is a Python keyword.
PasswordThrottle = TypedDict(
    "PasswordThrottle",
    {"per_source": tuple[int, int], "global": tuple[int, int], "max_sources": int},
    total=False,
)

@type_check_only
class ForwarderSaveCounters(TypedDict):
    """One Notification Forwarder's Subscribed_Recipients save totals, saturating at 2**64-1."""
    failed_saves: int

@type_check_only
class EventNotificationCounters(TypedDict):
    """Undelivered event notifications, and confirmed ones that waited for an invoke ID or COV fanouts that stopped waiting; zero at each start; independent u64 totals, saturating at 2**64-1."""
    notification_class_missing: int
    recipient_list_unavailable: int
    recipient_list_invalid: int
    recipient_list_too_long: int
    device_recipient_unbound: int
    recipient_unroutable: int
    confirmed_broadcast_recipient: int
    confirmed_waited_for_invoke_id: int
    confirmed_rejected: int
    confirmed_unanswered: int
    unconfirmed_send_failed: int
    apdu_too_large: int
    received_not_forwarded: int
    forwarding_cap_dropped: int
    received_not_logged: int
    lane_full: int
    lanes_entries_full: int
    lanes_full: int
    cov_wait_expired: int

@type_check_only
class DccOutcomeCounters(TypedDict):
    """Independent u64 lifetime totals, saturating at 2**64-1; not an audit log."""
    accepted_total: int
    policy_denied_total: int
    password_failure_total: int
    deprecated_denied_total: int
    malformed_total: int
    throttled_total: int

@type_check_only
class ReinitOutcomeCounters(TypedDict):
    """ReinitializeDevice password refusals (#2915): independent u64 lifetime totals, saturating at 2**64-1; not an audit log."""
    password_failure_total: int
    throttled_total: int

@type_check_only
class ScPortActivationStatus(TypedDict):
    """Whether a server puts changes to its BACnet/SC Network Port into
    effect (#2852), as its start decided.

    ``activates`` is true only for the ``state`` ``"activates"``. Otherwise
    the port is read-only to peers: ``"not_configured"`` (no
    ``on_reinitialize`` or no certificate storage), ``"no_port_takes_changes"``
    (no BACnet/SC port, or one below protocol revision 24) or
    ``"storage_refused"``, when the start could not save to the storage, on a
    full disk say: ``port`` is then the Network Port's instance and ``error``
    what the storage said, and both are None in every other state. Storage
    that can never keep a change refuses the start at 24 instead.
    ``"other"`` is a reason this release has no name for.

    ``storage_rollback_failures`` counts, since start, the saves that were
    to put storage back to what runs after an activation was refused (by
    ``on_reinitialize``, or by the link once storage kept the set) and
    failed, each also logged at warning. Above zero, storage holds a refused
    set, and the next start runs it in place of what runs now: fix the
    storage, then activate a set before the device restarts so that the two
    agree again, or accept that the restart puts the refused set in force."""

    activates: bool
    state: Literal["activates", "not_configured", "no_port_takes_changes", "storage_refused", "other"]
    port: int | None
    error: str | None
    storage_rollback_failures: int

@type_check_only
class ScNpduDropCounts(TypedDict):
    """Owned, queue-wide lifetime counters for one started SC transport."""

    control_rate_drops: int
    fairness_drops: int
    full_drops: int
    closed_drops: int


@type_check_only
class RequestAdmissionCounters(TypedDict):
    """Independent counter samples, not a transactionally atomic aggregate.

    ``confirmed_peak_active`` is the most confirmed handlers live at once
    since start, protected recovery handlers included.
    """
    recovery_active: int
    recovery_admitted_total: int
    recovery_overloaded_total: int
    confirmed_active: int
    confirmed_peak_active: int
    confirmed_admitted_total: int
    confirmed_overloaded_total: int
    confirmed_global_overloaded_total: int
    confirmed_peer_overloaded_total: int
    confirmed_shutdown_rejected_total: int
    unconfirmed_active: int
    unconfirmed_admitted_total: int
    unconfirmed_overloaded_total: int
    unconfirmed_global_overloaded_total: int
    unconfirmed_peer_overloaded_total: int
    unconfirmed_shutdown_rejected_total: int
    abort_active: int
    abort_admitted_total: int
    confirmed_fallback_dropped_total: int
    abort_shutdown_rejected_total: int
    segmented_global_overloaded_total: int
    segmented_peer_overloaded_total: int

@final
class ReinitializeRequest:
    """A ReinitializeDevice request handed to ``on_reinitialize`` and
    ``after_reinitialize`` (#1566). The addresses are what the request
    claims, not an authenticated identity. Not copyable or picklable."""

    @property
    def state(self) -> ReinitializedState:
        """The requested state."""
        ...

    @property
    def source_mac(self) -> bytes:
        """The immediate link source: the requester, or the last router."""
        ...

    @property
    def source_network(self) -> Optional[int]:
        """The originating network of a routed request, else None."""
        ...

    @property
    def source_address(self) -> Optional[bytes]:
        """The originating MAC of a routed request, else None."""
        ...

    @property
    def invoke_id(self) -> int: ...

    def __repr__(self) -> str: ...


@final
class ShedRequest:
    """A Load Control shed request handed to the ``shed`` callable of
    ``BACnetServer.add_load_control`` (#2479). Not copyable or picklable."""

    @property
    def requested(self) -> ShedLevel:
        """Requested_Shed_Level."""
        ...

    @property
    def shed_level(self) -> Optional[int]:
        """For a level request, the index in ``shed_levels`` of the level
        whose action it selects: the one requested, or the nearest below.
        None for a percent or an amount, or with no level at or below it."""
        ...

    @property
    def start_time(self) -> tuple[BACnetDate, BACnetTime]:
        """Start_Time."""
        ...

    @property
    def shed_duration(self) -> int:
        """Shed_Duration, in minutes."""
        ...

    @property
    def duty_window(self) -> int:
        """Duty_Window, in minutes."""
        ...

    @property
    def full_duty_baseline(self) -> Optional[float]:
        """Full_Duty_Baseline in kilowatts, or None while none is served."""
        ...

    @property
    def started(self) -> bool:
        """Whether Start_Time has come."""
        ...

    def __repr__(self) -> str: ...


ReinitializeHandler = Callable[
    [ReinitializeRequest], Union[None, bool, tuple[ErrorClass, ErrorCode]]
]
"""``on_reinitialize``: None or True accepts, False refuses with SERVICES /
SERVICE_REQUEST_DENIED, an ``(ErrorClass, ErrorCode)`` tuple refuses with
those. It must return at once and be a plain function; it runs while the
device's objects are locked, so it must never wait on the event loop or another
thread."""

AfterReinitialize = Callable[[ReinitializeRequest], Optional[Awaitable[None]]]
"""``after_reinitialize``: runs on the event loop once an accepted request's
SimpleACK has been handed to the transport (on MS/TP: queued for the token);
a returned coroutine runs as a task."""


@final
class MutationContext:
    """One mutation a ``mutation_policy`` callable is asked to allow
    (#1966): a frozen, redacted copy of the request. It holds the target's
    coordinates, never written values or file data. The addresses are what
    the request claims, not an authenticated identity. Its repr shows the
    service and invoke ID only. Not copyable or picklable."""

    @property
    def service(self) -> Literal[
        "write_property", "write_property_multiple", "create_object",
        "delete_object", "add_list_element", "remove_list_element",
        "atomic_write_file", "subscribe_cov", "subscribe_cov_property",
        "subscribe_cov_property_multiple", "write_group",
    ]:
        """The service. WritePropertyMultiple asks once per element and
        WriteGroup once per Channel."""
        ...

    @property
    def object_identifier(self) -> Optional[ObjectIdentifier]:
        """The target object (the Channel for WriteGroup, the File for
        AtomicWriteFile); None for a CreateObject that names only a type and
        for SubscribeCOVPropertyMultiple."""
        ...

    @property
    def object_type(self) -> Optional[ObjectType]:
        """The target's type, also for a CreateObject by type; None for
        SubscribeCOVPropertyMultiple."""
        ...

    @property
    def property_identifier(self) -> Optional[PropertyIdentifier]:
        """The property written, listed or subscribed to, else None."""
        ...

    @property
    def array_index(self) -> Optional[int]: ...

    @property
    def priority(self) -> Optional[int]:
        """The write priority of a WriteProperty, a WritePropertyMultiple
        element or a WriteGroup, when there is one."""
        ...

    @property
    def source_mac(self) -> bytes:
        """The immediate link source: the requester, or the last router."""
        ...

    @property
    def source_network(self) -> Optional[int]:
        """The originating network a routed request claims, else None."""
        ...

    @property
    def source_address(self) -> Optional[bytes]:
        """The originating MAC a routed request claims, else None."""
        ...

    @property
    def provenance(self) -> Literal["unverified", "relayed_origin", "hub_channel", "direct_peer"]:
        """How the request arrived: ``unverified`` for B/IP, B/IPv6, MS/TP
        and Ethernet, ``relayed_origin`` through a BACnet/SC hub."""
        ...

    @property
    def principal(self) -> Optional[bytes]:
        """The SHA-256 of the originating peer's verified leaf certificate,
        for a direct BACnet/SC connection without a routed source. A Python
        server has no direct SC listener, so this is None."""
        ...

    @property
    def forwarding_peer_principal(self) -> Optional[bytes]:
        """The SHA-256 of the forwarding direct SC peer's leaf certificate,
        a router included; None, like ``principal``, for a Python server."""
        ...

    @property
    def certificate(self) -> None:
        """Always None: a Python server has no direct BACnet/SC listener,
        and hub-relayed, routed and non-SC requests carry no certificate."""
        ...

    @property
    def forwarding_peer_certificate(self) -> None:
        """Always None, for the reason ``certificate`` gives."""
        ...

    @property
    def invoke_id(self) -> Optional[int]:
        """A confirmed request's invoke ID; None for WriteGroup."""
        ...

    def __repr__(self) -> str: ...


MutationHandler = Callable[[MutationContext], bool]
"""A ``mutation_policy`` callable: True allows the mutation, False denies it
with SERVICES / SERVICE_REQUEST_DENIED (a denied WriteGroup Channel is
skipped silently).

It runs with no database lock held, on a worker thread of its own while the
request waits, and is asked about all of a WritePropertyMultiple's elements
before any is written. A callable that blocks delays only its own request,
not other clients or ``stop()``, which drops that request. But a callable
that never returns keeps the process from exiting: interpreter exit waits for
every thread inside the bindings. Still decide from the context alone,
synchronously and quickly; binding operations started from it are refused.

An exception, a value other than a bool, or interpreter shutdown denies. The
denied mutation changes nothing, but earlier elements of the same
WritePropertyMultiple stay written, and the callable can be asked about an
element the request never reaches, when an earlier one fails as it is
written."""


@final
class ScPortChangeContext:
    """One change a peer asks of the device's BACnet/SC port, which an
    ``sc_port_change_policy`` callable (``port_change_policy`` on
    ``BACnetNode.sc``) allows or denies (#2852): a frozen, redacted copy of
    the request. It never holds an octet written to a certificate File nor a
    setting's new value. The addresses are what the request claims, not an
    authenticated identity. Not copyable or picklable."""

    @property
    def port(self) -> int:
        """The instance number of the Network Port that would change."""
        ...

    @property
    def kind(self) -> Literal[
        "operational_certificate", "issuer_certificate_1",
        "issuer_certificate_2", "direct_initiate", "direct_accept",
        "command", "activate", "other",
    ]:
        """What would change: a certificate, by a write to its File; a
        direct-connect setting; ``"command"``, a write to the port's
        Command, whose value is in ``command``; or ``"activate"``, a
        ReinitializeDevice that puts what is ``pending`` into effect.
        ``"other"`` is a change this release has no name for: deny it."""
        ...

    @property
    def command(self) -> Optional[int]:
        """The value written to Command, for ``kind`` ``"command"``."""
        ...

    @property
    def pending(self) -> tuple[str, ...]:
        """For ``"activate"``, what waits to go into effect, in the names
        ``kind`` uses; empty for any other kind."""
        ...

    @property
    def source_mac(self) -> bytes:
        """The immediate link source: the requester, or the last router."""
        ...

    @property
    def source_network(self) -> Optional[int]:
        """The originating network a routed request claims, else None."""
        ...

    @property
    def source_address(self) -> Optional[bytes]:
        """The originating MAC a routed request claims, else None."""
        ...

    @property
    def provenance(self) -> Literal["unverified", "relayed_origin", "hub_channel", "direct_peer"]:
        """How the request arrived, as ``MutationContext.provenance`` gives
        it. Through a hub it is ``relayed_origin``: the hub, not the peer's
        certificate, vouches for ``source_mac``."""
        ...

    @property
    def principal(self) -> Optional[bytes]:
        """The SHA-256 of the originating peer's verified leaf certificate,
        for a direct BACnet/SC connection without a routed source. A Python
        server has no direct SC listener, so this is None."""
        ...

    @property
    def forwarding_peer_principal(self) -> Optional[bytes]:
        """The SHA-256 of the forwarding direct SC peer's leaf certificate,
        a router included; None, like ``principal``, for a Python server."""
        ...

    @property
    def invoke_id(self) -> int:
        """The request's invoke ID."""
        ...

    def __repr__(self) -> str: ...


ScPortChangeHandler = Callable[[ScPortChangeContext], bool]
"""An ``sc_port_change_policy`` callable: True allows the change, False
denies it with SERVICES / SERVICE_REQUEST_DENIED.

It runs as a ``MutationHandler`` does: with no database lock held, on a
worker thread of its own while the request waits. An exception, a value
other than a bool, or interpreter shutdown denies. ``mutation_policy`` is
asked too, and both must allow a write."""


@final
class BACnetServer:
    """BACnet server that hosts objects and responds to client requests.

    For SC, sc_ca_cert, sc_client_cert, and sc_client_key must be nonempty
    paths; omission, None, or empty strings raise ValueError at construction.
    Their None defaults preserve non-SC use and positional layout only.
    start() loads the explicit site CA and operational cert/key, each file read
    up to 1 MiB, before dialing or draining registrations. Local TLS
    configuration errors, a larger file included, raise RuntimeError;
    repair the files and retry on the same server. So does any other refused
    start: a ``registered_network_port`` that names no Network Port or
    differs from the transport's, an SC hub that refuses the dial, a Device
    that cannot be prepared (#2748), and a refusal inside the Rust server's
    own startup, such as a transport that will not bind (#2752). Only a
    cancel that lands once the registrations are in the Rust server's
    builder drops them: an SC dial waits before that hand-off, while a
    B/IP, B/IPv6 or MS/TP start hands them over at once.

    Every ``add_*`` builder checks its object at the call (#2711, #2748):
    instance 4194303 raises BacnetError; an identifier or name the Device or
    an earlier registration already has raises ValueError. A repeated
    identifier is refused, not replaced: register each object once.

    SC also requires keyword-only sc_device_uuid: exactly 16 bytes, not all zero,
    copied at construction. Missing, None, wrong length, or all-zero values
    raise ValueError after credential-presence validation, before file/network I/O.
    Provision before deployment and durably reuse the same UUID for the device's
    lifetime. No generation, persistence, change detection, or version/variant
    enforcement is provided. Non-SC transports ignore this option.

    Segmentation defaults to SEGMENTED_BOTH, as the Rust server's and the
    endpoints' do (#2617); ``segmentation_supported=Segmentation.NO_SEGMENTATION``
    keeps every request and answer to one APDU. While it segments,
    apdu_segment_timeout_ms must be positive; it supplies Device
    APDU_SEGMENT_TIMEOUT, response SegmentACK waits, and the 4*Tseg receive
    inactivity timer. A separate 16-second
    no-progress resource limit aborts abandoned request transfers with OTHER.

    ``device_instance`` takes 0 to 4194302. Instance 4194303 is reserved, as
    no object may have it, so it, or anything larger, raises ValueError at
    construction (#2171).

    ``await endpoint.server()`` returns this class too (#2617): the server
    the endpoint's node runs on the endpoint's one address, with its
    objects and the endpoint's server keywords. Its runtime calls work as
    here. Its ``start()`` and ``stop()`` raise RuntimeError, since the
    endpoint starts it and the endpoint's ``close()`` stops it, after which
    its calls raise RuntimeError too; so do its ``add_*`` and ``configure_*``
    calls, since the endpoint configures it before its start.

    Usage::

        server = BACnetServer(device_instance=1234, device_name="My Device")
        server.add_analog_input(1, "Temperature", units=62)
        await server.start()

    For B/IP, ``interface`` accepts an IPv4 literal or the exact OS interface
    name (the adapter friendly name on Windows), resolved once, at
    construction, to one usable IPv4 address; ``broadcast_address`` is not
    derived from it. See "Selecting an interface" in docs/python-api.md.
    """

    def __new__(
        cls,
        device_instance: int,
        device_name: str = "BACnet Device",
        interface: str = "0.0.0.0",
        port: int = 0xBAC0,
        broadcast_address: str = "255.255.255.255",
        transport: str = "bip",
        sc_hub: Optional[str] = None,
        sc_vmac: Optional[bytes] = None,
        sc_ca_cert: Optional[str] = None,
        sc_client_cert: Optional[str] = None,
        sc_client_key: Optional[str] = None,
        sc_heartbeat_interval_ms: Optional[int] = None,
        sc_heartbeat_timeout_ms: Optional[int] = None,
        ipv6_interface: Optional[str] = None,
        dcc_password: Optional[str] = None,
        reinit_password: Optional[str] = None,
        *,
        mutation_policy: Literal["permissive", "deny_all", "read_only"] | MutationHandler = ...,
        dcc_policy: str = "deny_all",
        dcc_source_restriction: list[tuple[int | None, bytes]] | None = None,
        dcc_disable_rate_limit: tuple[int, int] | None = None,
        serial_port: Optional[str] = None,
        mstp_baud: int = 38400,
        mstp_mac: int = 1,
        mstp_max_master: int = 127,
        mstp_max_info_frames: int = 1,
        mstp_extended_frames: bool = False,
        mstp_echo: bool = False,
        mstp_echo_grace_ms: Optional[int] = None,
        mstp_transmit_latency_pad_ms: Optional[int] = None,
        mstp_usage_timeout_ms: Optional[int] = None,
        mstp_reply_timeout_ms: Optional[int] = None,
        max_confirmed_in_flight: int = 64,
        max_unconfirmed_in_flight: int = 32,
        max_confirmed_in_flight_per_peer: int = 16,
        max_unconfirmed_in_flight_per_peer: int = 8,
        confirmed_recovery_reserve: int = 4,
        max_recovery_in_flight_per_peer: int = 1,
        max_segmented_responses_per_peer: int = 8,
        rpm_max_result_elements: int = 256,
        rpm_max_service_ack_bytes: int = 16384,
        alarm_summary_max_objects: int = 4096,
        alarm_summary_max_service_ack_bytes: int = 16384,
        enrollment_summary_max_objects: int = 4096,
        enrollment_summary_max_service_ack_bytes: int = 16384,
        atomic_read_file_max_requested_stream_octets: int = 16384,
        atomic_read_file_max_requested_records: int = 256,
        atomic_read_file_max_service_ack_bytes: int = 16384,
        atomic_write_file_max_stream_payload_octets: int = 16384,
        atomic_write_file_max_records: int = 256,
        atomic_write_file_max_record_payload_bytes: int = 16384,
        read_range_max_returned_items: int = 256,
        read_range_max_service_ack_bytes: int = 16384,
        event_information_max_objects: int = 4096,
        event_information_max_returned_summaries: int = 256,
        event_information_max_service_ack_bytes: int = 16384,
        sc_device_uuid: Optional[bytes | bytearray] = None,
        registered_network_port: Optional[int] = None,
        cov_policy: CovPolicy | None = None,
        time_sync_policy: TimeSyncPolicy | None = None,
        password_throttle: PasswordThrottle | None = None,
        utc_offset_minutes: int = 0,
        daylight_savings: bool = False,
        clock_zone_writable: bool = False,
        device_storage_path: Optional[str] = None,
        share_port_by_address: bool = False,
        share_wildcard_port: bool = False,
        segmentation_supported: Segmentation = ...,
        apdu_segment_timeout_ms: int = 5000,
        bbmd: Optional[Bbmd] = None,
        foreign_device: Optional[ForeignDevice] = None,
        multicast: Optional[Multicast] = None,
        sc_npdu_per_origin_limit: int | None = None,
        sc_control_rate_limit: tuple[int, int] | None = None,
        on_reinitialize: Optional[ReinitializeHandler] = None,
        after_reinitialize: Optional[AfterReinitialize] = None,
        protocol_revision: int = 22,
        sc_key_exchange: ScKeyExchangePolicy | None = None,
        sc_peer_chain_limit: int | None = None,
        sc_hub_name_check: ScHubNameCheck | None = None,
        sc_hub_key_pins: Sequence[str] | None = None,
        sc_authentication: ScAuthenticationPolicy | None = None,
        reconnect: Optional[ScReconnect] = None,
        sc_port_change_policy: Literal["deny_all"] | ScPortChangeHandler | None = None,
        sc_certificate_storage: Optional[str] = None,
    ) -> BACnetServer:
        """``sc_key_exchange`` (#2871, SC only, else ValueError): the TLS
        key-exchange policy of every hub dial, an ``ScKeyExchangePolicy``
        name; any other value raises ValueError. None, the default, is
        ``"prefer-hybrid"``.

        ``sc_peer_chain_limit`` (#2891), ``sc_hub_name_check`` and
        ``sc_hub_key_pins`` (#2855), and ``sc_authentication`` (#2872),
        each SC only, else ValueError: as on ``BACnetClient``.

        ``reconnect`` (SC only, else ValueError): an ``ScReconnect``, how
        the server dials its hub again after a lost connection, as on
        ``BACnetClient``. None, the default, does not reconnect.

        ``sc_port_change_policy`` (#2852, SC only, else ValueError): who may
        change the certificates and settings of the server's BACnet/SC
        Network Port, which peers can from ``protocol_revision=24``.
        ``"deny_all"``, which None also means, lets no peer; a callable
        decides each change from its ``ScPortChangeContext``. A
        ``mutation_policy`` that lets peers write does not let them change
        the port. Given below revision 24 it raises ValueError, as does a
        callable beside ``mutation_policy="deny_all"`` or ``"read_only"``:
        it would never be asked.

        ``sc_certificate_storage`` (#2852, SC only, else ValueError): the
        file that keeps the port's certificates. Until a certificate has
        been activated, each start runs ``sc_ca_cert`` and
        ``sc_client_cert`` as they are then. Once one has, all those the port
        ran at that moment run from the first dial of each start, and those
        two are ignored, a CA taken out of them included, until the file is
        deleted: a start that ignores them logs a warning with both sets'
        fingerprints. An activated direct-connect setting is kept on its own
        and leaves the certificates to ``sc_ca_cert`` and
        ``sc_client_cert``. While the port lends a ``hub`` those two run, and
        activated certificates stay in the file. The file holds certificates,
        never a key. Keep its directory writable by this process's user
        alone. On Unix a directory or file others can write to is refused;
        on Windows nothing checks who can write the file or its directory
        (no access control list is read, #3113), so keep that directory to
        the device's own account. A start at revision 24 is refused, before
        it dials, where a save can never be made durable: on a file system
        that can't synchronize a directory (on Windows a save is written
        through, #3078; on a network share that promise is the share's
        server's to keep). Both keywords need the port,
        ``add_sc_network_port``, or ``start()`` raises ValueError.

        ``mutation_policy`` (keyword-only, default ``"permissive"``): who
        may change the server's objects. ``"permissive"`` lets every peer,
        ``"deny_all"`` none, COV subscriptions included, and a callable
        decides each mutation from its ``MutationContext``.
        ``"read_only"`` (#2617) refuses every write, create, delete, list
        change, file write and WriteGroup Channel write and answers the
        three COV subscription services: the stance of the Rust
        ``read_only_server()``. It leaves time synchronization to
        ``time_sync_policy``; ``{"enabled": False}`` there keeps peers off
        the clock too. Any other string raises ValueError, any other type
        TypeError.

        ``dcc_password`` and ``reinit_password`` hold 1 to 20
        characters; a longer one (#2060) or an empty one (#2094) raises
        ValueError here. None configures no password. ``reinit_password``
        needs ``on_reinitialize``: without a handler every
        ReinitializeDevice is refused before its password is compared, so
        ``start()`` raises BacnetError naming both.

        ``password_throttle`` (keyword-only, default None: the defaults): a
        ``PasswordThrottle`` dict for the throttle on wrong ``dcc_password``
        and ``reinit_password`` guesses (#2915), which is always on. A
        source out of guesses gets PASSWORD_FAILURE for the right password
        too until a token comes back. A key it doesn't have, or a value of
        the wrong type, raises TypeError; a negative or oversized integer
        OverflowError; a value out of range ValueError.

        ``protocol_revision`` (keyword-only, default 22): the
        Protocol_Revision the device claims, 22, 23 or 24 (#2846). The
        Device's Protocol_Revision reads it, and
        Protocol_Object_Types_Supported has the length that revision gives
        it: 63 bits at 22 and 23, 65 at 24. An ``add_*`` call for something
        a later revision added raises ValueError naming the revision to
        claim: ``add_color`` and ``add_color_temperature``, and a lighting
        output's trim and colour keywords, need ``protocol_revision=24``.
        Any other integer raises ValueError naming the three.

        With ``transport="sc"``, 24 lets peers change the port's
        certificates (#2852), so ``start()`` refuses it with BacnetError,
        before it dials the hub, unless the server has all of: ``add_sc_network_port``, one port;
        ``sc_certificate_storage``; ``on_reinitialize``; ``reconnect``;
        heartbeat and reconnect times of whole seconds; a client certificate
        file with one certificate and no intermediates, a CA file with at
        most two; and a key that can sign a certificate signing request. The
        error names what is missing.

        ``on_reinitialize`` (default None): carry out ReinitializeDevice
        (#1566). It is called with a ``ReinitializeRequest`` once a request
        has passed its password and state checks, while the server holds its
        object database, so it must return at once: no awaiting, no blocking,
        and no other ``rusty_bacnet`` call (one would raise RuntimeError).
        That check sees only its own thread: never wait on the event loop or
        another thread from it (``run_coroutine_threadsafe(...).result()``,
        ``Thread.join``, any future's ``.result()``), which deadlocks the
        server. An ``async def`` handler is answered SERVICES / OTHER.
        Return None or True to accept, False to refuse with SERVICES /
        SERVICE_REQUEST_DENIED, or an ``(ErrorClass, ErrorCode)`` tuple to
        refuse with those. An exception, or any other return value, answers
        SERVICES / OTHER and goes to ``sys.unraisablehook``. Without it every
        request is refused. With it, a registered BBMD port's BDT and
        foreign-device rows take writes, which ACTIVATE_CHANGES or WARMSTART
        puts into effect.

        ``after_reinitialize`` (default None; needs ``on_reinitialize``):
        called with the ``ReinitializeRequest`` on the event loop that
        started the server, once the accepted request's SimpleACK has been
        handed to the transport. Restart, back up or restore here. It never
        runs for a refused request, nor after a ``stop()`` that began before
        the hand-off. A coroutine it returns runs as a task. On MS/TP, handed
        off means queued: the frame still waits for the token, so stopping
        at once can drop the reply; wait a short while first.

        ``share_port_by_address`` (B/IP only, default False): bind the
        interface address itself, so devices on other addresses of this host
        can share the port. Needs an explicit interface and a nonzero port;
        broadcasts and unicast are still handled in the order they arrived.

        ``share_wildcard_port`` (B/IP and B/IPv6 only, default False): share
        an explicitly requested port with other sockets on this host that
        bind it the same way. By default the server claims its port, so a
        second bind of it fails, and ``start()`` raises when another socket
        holds it. With sharing, broadcasts reach every socket on the port,
        but each unicast reaches only one of them; prefer
        ``share_port_by_address`` (B/IP) or separate ports. macOS and the
        BSDs never let two sockets share one address and port this way, so
        there the keyword only lets a stack bound to ``0.0.0.0`` or ``::``
        start beside one bound to a specific address (a B/IPv6 foreign
        device), or the reverse. Another transport raises ValueError.

        ``utc_offset_minutes`` / ``daylight_savings`` (keyword-only,
        default 0 and False): the zone the Device clock starts in, as
        ``set_clock_zone`` takes them and checked the same way, at
        construction. Every ``start()`` begins in it, so the Schedule pass
        that runs as the server starts already judges local time there;
        ``set_clock_zone`` changes it while the server runs, until ``stop()``.

        ``clock_zone_writable`` (keyword-only, default False): let peers
        write the Device's UTC_Offset and Daylight_Savings_Status. Off, both
        are read-only on the wire, as before. On, a WriteProperty or
        WritePropertyMultiple of either moves the clock as
        ``set_clock_zone`` does, and an Audit Reporter monitoring the Device
        reports it like any write. UTC_Offset takes a multiple of 15 within
        -1440..=1440 (else VALUE_OUT_OF_RANGE), Daylight_Savings_Status a
        BOOLEAN. Without ``device_storage_path`` a written zone lasts until
        ``set_clock_zone``, which is newer, or ``stop()``; the next
        ``start()`` uses the constructor's zone. With it, the written half
        is kept and wins over the constructor's zone at the next start.

        ``device_storage_path`` (keyword-only, default None): the file in
        which the Device keeps what peers write to it (#2730): a written
        Description, and with ``clock_zone_writable`` a written UTC_Offset
        and Daylight_Savings_Status. Each such write is saved before it is
        answered, and the next server started on the same path serves it
        again. Without it the writes are answered and served until
        ``stop()``, then lost. The Device has no Tags row. A relative path
        is resolved against the current directory here. A missing file or
        directory starts with nothing kept; ``start()`` raises BacnetError,
        naming the path, for a file it can't read or load (damaged, from a
        newer release, or another Device's, which names both Devices: remove
        or move it, or give each instance its own path), and leaves the file
        alone. A write whose save fails is refused with DEVICE /
        OPERATIONAL_PROBLEM. One server at a time per path; an empty path
        raises BacnetError, as an object's ``storage_path`` does. The full
        rules are in docs/rust-api.md, "The Device's storage".

        ``bbmd`` / ``foreign_device`` (at most one, else ValueError): run
        the device as a BBMD (B/IP only), or register it with a BBMD on
        another subnet as a foreign device (#938). ``foreign_device`` also
        applies to ``transport="ipv6"`` with a B/IPv6 BBMD (#1941). See
        ``Bbmd`` and ``ForeignDevice``. A registered Network Port reports
        the mode in BACnet_IP_Mode (normal 0, foreign 1, BBMD 2), or on
        B/IPv6 in BACnet_IPv6_Mode (normal 0, foreign 1).

        ``registered_network_port`` (B/IP or B/IPv6, 1 to 255): the Network
        Port object, added with ``add_bip_network_port`` (``transport="bip"``)
        or ``add_bip6_network_port`` (``transport="ipv6"``), that represents
        the server's link. Start checks the object's address and UDP port
        against the transport's, then publishes the bound port. A B/IPv6
        port also publishes its VMAC and multicast group, and reports
        BACnet_IPv6_Mode NORMAL (0), or FOREIGN (1) with ``foreign_device=``
        and its FD_BBMD_Address and FD_Subscription_Lifetime rows. With
        ``on_reinitialize``, a client may write those two rows; a
        ReinitializeDevice ACTIVATE_CHANGES then registers with the new
        values at once.

        ``sc_npdu_per_origin_limit`` (SC only, default None): maximum
        queued, unconsumed NPDUs per ingress path and source. None keeps 32;
        explicit values must be 1 through 256. Invalid values or a non-SC
        transport raise ValueError before file or network I/O. Negative or
        unrepresentably large values raise OverflowError. The aggregate
        receive queue remains 256; see ``sc_npdu_drop_counts``.

        ``sc_control_rate_limit`` (SC only, default None): ``(burst,
        per_second)``, the network-layer messages one source may send back to
        back and then each second (#1969). None keeps 256 then 32 a second.
        The burst must be 1 through 4096 and the rate at least 1; invalid
        values or a non-SC transport raise ValueError before file or network
        I/O, and negative values raise OverflowError. A message over its
        source's budget is dropped and counted in ``control_rate_drops``.

        ``mstp_extended_frames`` (MS/TP only, default False): take and send
        extended frames (Types 32 and 33), which carry NPDUs of up to 1497
        octets, so the device accepts APDUs of up to 1476 instead of 480.

        ``mstp_echo`` and ``mstp_echo_grace_ms`` (MS/TP only) declare an
        adapter that returns every octet this station sends, as for
        ``BACnetClient``; a negative grace, or one above 4294967295, raises
        OverflowError when the server is built.

        ``mstp_transmit_latency_pad_ms``, ``mstp_usage_timeout_ms`` and
        ``mstp_reply_timeout_ms`` (MS/TP only) set the transmit-latency pad
        and the two timeouts, in milliseconds, as for ``BACnetClient``."""
        ...
    @property
    def protocol_revision(self) -> int:
        """The Protocol_Revision this server's device claims (#2846): the
        constructor's ``protocol_revision``, 22 unless given; on an
        endpoint's server, the endpoint's. The Device's Protocol_Revision
        reads the same."""
        ...

    # --- Analog objects ---
    def add_analog_input(self, instance: int, name: str, units: EngineeringUnits | int = 62, present_value: float | None = None, *, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, high_limit: float | None = None, low_limit: float | None = None, deadband: float | None = None, limit_enable: BitString | None = None, time_delay: int | None = None, time_delay_normal: int | None = None, storage_path: Optional[str] = None, clear_written_reporting: bool = False) -> None:
        """The nine analog, binary and multi-state builders check each
        registration as the endpoints' builders do, in the same order
        (#2711), before anything is kept: instance 4194303 or past raises
        BacnetError; an object identifier or name the Device or an earlier
        registration already has raises ValueError (a repeated identifier
        used to replace the earlier object silently); then the profile
        keywords and the values. A refused registration leaves the others
        for start and touches no ``storage_path`` file, even with
        ``clear_written_reporting=True``. ``present_value`` must
        be finite: NaN or an infinity raises BacnetProtocolError
        VALUE_OUT_OF_RANGE. On an Analog Input it counts as a reading from
        the application; None gives none, and Present_Value starts at 0.0.
        A multi-state builder takes 1 to 1024 states; another count raises
        BacnetError.

        ``tags``, ``profile_location`` and ``profile_name`` provision the
        optional Tags, Profile_Location and Profile_Name rows; each is served
        only when given. Tags takes writes over the network, the other two
        are read-only. A tag name with a semicolon, a tag value that isn't
        primitive, a location whose URI scheme isn't http, https or bacnet,
        or a profile name without its vendor-number prefix (``"555-room"``)
        raises BacnetProtocolError, and wrong shapes TypeError or
        ValueError.

        ``storage_path`` (a ``str``) keeps the reporting settings a peer
        writes (Notification_Class, Event_Enable, Notify_Type,
        Event_Detection_Enable, Event_Message_Texts_Config and the
        Event_Algorithm_Inhibit pair) and a written Description in that
        file: such a write is saved before it is answered, refused when it
        can't be, and served again after a restart; a Description past
        16 KiB is refused with NO_SPACE_TO_WRITE_PROPERTY. The analog,
        binary and multi-state builders keep the event algorithm parameters
        a peer writes there too, and the restarted object's event detection
        uses them: Time_Delay and Time_Delay_Normal on all nine, High_Limit,
        Low_Limit, Deadband and Limit_Enable on the analog ones, Alarm_Value
        on a Binary Input or Value, and Alarm_Values on a Multi-state Input
        or Value. The three multi-state builders keep a written State_Text
        there too, and with it the state count, which the restarted object
        takes over ``number_of_states``; with ``storage_path`` a write
        leaving more than 1,024 labels or a label past 512 octets of UTF-8
        is refused with NO_SPACE_TO_WRITE_PROPERTY. ``add_access_door``,
        ``add_access_zone`` and ``add_event_enrollment`` keep theirs too,
        as each says.
        ``clear_written_reporting=True`` drops what was saved first,
        Description and parameters included, so the object starts from its
        defaults. A file that doesn't load, or holds a value the object
        refuses on the wire, raises BacnetError, with the clear too: the
        file is read before it is cleared. One such value doesn't:
        saved Alarm_Values naming a state past the object's count are
        restored as written. A peer that added a state and listed it
        leaves the State_Text that added it saved beside the list, so the
        count comes back with it. A list naming a state past the count can
        still arise two ways: a file holding no State_Text (one saved
        before State_Text was kept among them) on an object now built with
        a smaller ``number_of_states``, and an ``alarm_values`` keyword,
        checked against ``number_of_states`` before the file is read,
        beside a restored State_Text with fewer states. Either way the
        object serves the list. A Multi-state Input reports no fault and
        alarms on the states it has; a Multi-state Value reports
        CONFIGURATION_ERROR and is in FAULT, raising no OFFNORMAL on any
        listed state, until a list within its states is written. Every analog, binary and
        multi-state builder takes both, as do ``add_access_door``,
        ``add_access_zone``, ``add_event_enrollment`` and
        ``add_alert_enrollment``.

        The parameter keywords configure those parameters (#2410):
        ``high_limit``, ``low_limit`` and ``deadband`` (floats),
        ``limit_enable`` (a ``BitString`` of two bits, low limit first, the
        form a read of Limit_Enable gives: ``BitString(6, b"\\x40")`` enables
        the high limit alone), and ``time_delay`` and ``time_delay_normal``
        (seconds) on the analog builders; ``alarm_value`` (0 or 1, for
        INACTIVE or ACTIVE) and the delays on a Binary Input or Value;
        ``alarm_values`` (a list of states) and the delays on a Multi-state
        Input or Value; the delays alone on a Binary or Multi-state Output.
        None leaves the object's default. Each value is checked as a write
        of the property is, and one the object refuses raises
        BacnetProtocolError: VALUE_OUT_OF_RANGE for a non-finite limit, a
        negative deadband, an ``alarm_value`` past 1 or a state of 0 or
        past ``number_of_states``, and INVALID_DATA_ENCODING for a
        ``limit_enable`` that isn't two bits wide. A negative delay raises
        OverflowError.
        The keywords apply before storage attaches, so they are never saved:
        a value a peer wrote and the file holds is served over its keyword,
        and the keyword applies again on a start that passes
        ``clear_written_reporting=True``. A ``write_property_local`` of a
        parameter after the builder call is kept like a peer's write. An
        ``alarm_values`` keyword is checked against ``number_of_states``,
        so a restored State_Text with fewer states (#2414) leaves it naming
        a state past the count: a Multi-state Value then reports
        CONFIGURATION_ERROR."""
        ...
    def add_analog_output(self, instance: int, name: str, units: EngineeringUnits | int = 62, *, present_value: float | None = None, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, high_limit: float | None = None, low_limit: float | None = None, deadband: float | None = None, limit_enable: BitString | None = None, time_delay: int | None = None, time_delay_normal: int | None = None, storage_path: Optional[str] = None, clear_written_reporting: bool = False) -> None:
        """``present_value`` sets Relinquish_Default. The priority array starts
        empty, so Present_Value reads as that value until something is
        commanded. None keeps the object type's default.

        Profile and parameter keywords as on ``add_analog_input``."""
        ...
    def add_analog_value(self, instance: int, name: str, units: EngineeringUnits | int = 62, *, present_value: float | None = None, present_value_access: Literal["commandable", "writable", "read_only"] = "commandable", value_source_tracking: bool = False, audit_level: Literal["default", "none", "audit_config", "audit_all"] | None = None, auditable_operations: int | None = None, audit_priority_filter: int | Literal["inherit"] | None = None, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, high_limit: float | None = None, low_limit: float | None = None, deadband: float | None = None, limit_enable: BitString | None = None, time_delay: int | None = None, time_delay_normal: int | None = None, storage_path: Optional[str] = None, clear_written_reporting: bool = False) -> None:
        """Optional AV Audit rows: None is absent; priority 'inherit' is present NULL.

        ``present_value`` is the initial value. With
        ``present_value_access="commandable"`` (the default) it sets
        Relinquish_Default and the priority array starts empty, so
        Present_Value reads as that value until something is commanded; with
        "writable" or "read_only" it sets Present_Value directly. None keeps
        the object type's default.

        ``present_value_access`` is ``"commandable"`` (writes go through
        Priority_Array), ``"writable"`` (a write replaces Present_Value) or
        ``"read_only"`` (peers write it only while out of service).
        ``value_source_tracking`` serves Value_Source on a noncommandable
        object: the writer of the last Present_Value write, who alone may
        then correct it. A commandable object tracks its sources through
        Priority_Array already, so asking it to track raises ValueError.
        Profile and parameter keywords as on ``add_analog_input``."""
        ...

    # --- Binary objects ---
    def add_binary_input(self, instance: int, name: str, *, present_value: int | None = None, polarity: Polarity | int = 0, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, alarm_value: int | None = None, time_delay: int | None = None, time_delay_normal: int | None = None, storage_path: Optional[str] = None, clear_written_reporting: bool = False) -> None:
        """``present_value`` is the logical value (already after Polarity): it
        sets Present_Value, and the object derives its physical input state
        from it. It counts as a reading from the application; None gives
        none, and the object keeps its unset physical-input state.

        Profile and parameter keywords as on ``add_analog_input``.

        ``polarity`` is a ``Polarity`` or its number: NORMAL (0, the default)
        or REVERSE (1), which inverts the state ``set_physical_input_local``
        reports on its way to Present_Value. Any other int, negative
        included, raises BacnetProtocolError VALUE_OUT_OF_RANGE. Clients can
        read Polarity but not write it; ``set_polarity_local`` changes it
        later."""
        ...
    def add_binary_output(self, instance: int, name: str, *, present_value: int | None = None, polarity: Polarity | int = 0, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, time_delay: int | None = None, time_delay_normal: int | None = None, storage_path: Optional[str] = None, clear_written_reporting: bool = False) -> None:
        """``present_value`` sets Relinquish_Default. The priority array starts
        empty, so Present_Value reads as that value until something is
        commanded. None keeps the object type's default.

        Profile and parameter keywords as on ``add_analog_input``.

        ``polarity`` is a ``Polarity`` or its number: NORMAL (0, the default)
        or REVERSE (1), which inverts the state ``physical_output_local``
        gives for the commanded Present_Value. Any other int, negative
        included, raises BacnetProtocolError VALUE_OUT_OF_RANGE. Clients can
        read Polarity but not write it; ``set_polarity_local`` changes it
        later."""
        ...
    def add_binary_value(self, instance: int, name: str, *, present_value: int | None = None, present_value_access: Literal["commandable", "writable", "read_only"] = "commandable", value_source_tracking: bool = False, audit_level: Literal["default", "none", "audit_config", "audit_all"] | None = None, auditable_operations: int | None = None, audit_priority_filter: int | Literal["inherit"] | None = None, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, alarm_value: int | None = None, time_delay: int | None = None, time_delay_normal: int | None = None, storage_path: Optional[str] = None, clear_written_reporting: bool = False) -> None:
        """Optional BV Audit rows: None is absent; priority 'inherit' is present NULL.

        ``present_value`` is the initial value. With
        ``present_value_access="commandable"`` (the default) it sets
        Relinquish_Default and the priority array starts empty, so
        Present_Value reads as that value until something is commanded; with
        "writable" or "read_only" it sets Present_Value directly. None keeps
        the object type's default.

        Access, Value_Source and profile keywords as on ``add_analog_value``,
        parameter keywords as on ``add_analog_input``."""
        ...

    # --- Multi-state objects ---
    def add_multistate_input(self, instance: int, name: str, number_of_states: int, *, present_value: int | None = None, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, alarm_values: list[int] | None = None, time_delay: int | None = None, time_delay_normal: int | None = None, storage_path: Optional[str] = None, clear_written_reporting: bool = False) -> None:
        """``present_value`` sets Present_Value directly, as a reading from the
        application. None keeps the object type's default.

        Profile and parameter keywords as on ``add_analog_input``."""
        ...
    def add_multistate_output(self, instance: int, name: str, number_of_states: int, *, present_value: int | None = None, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, time_delay: int | None = None, time_delay_normal: int | None = None, storage_path: Optional[str] = None, clear_written_reporting: bool = False) -> None:
        """``present_value`` sets Relinquish_Default. The priority array starts
        empty, so Present_Value reads as that value until something is
        commanded. None keeps the object type's default.

        Profile and parameter keywords as on ``add_analog_input``."""
        ...
    def add_multistate_value(self, instance: int, name: str, number_of_states: int, *, present_value: int | None = None, present_value_access: Literal["commandable", "writable", "read_only"] = "commandable", value_source_tracking: bool = False, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, alarm_values: list[int] | None = None, time_delay: int | None = None, time_delay_normal: int | None = None, storage_path: Optional[str] = None, clear_written_reporting: bool = False) -> None:
        """``present_value`` is the initial value. With
        ``present_value_access="commandable"`` (the default) it sets
        Relinquish_Default and the priority array starts empty, so
        Present_Value reads as that value until something is commanded; with
        "writable" or "read_only" it sets Present_Value directly. None keeps
        the object type's default.

        Access, Value_Source and profile keywords as on ``add_analog_value``,
        parameter keywords as on ``add_analog_input``."""
        ...

    # --- Date/time/pattern objects ---
    def add_calendar(self, instance: int, name: str, *, date_list: Optional[list[CalendarEntry]] = None) -> None:
        """``date_list`` seeds Date_List with calendar entries, the form a typed
        read of it gives. An entry the Calendar refuses, such as a month
        outside 1 to 14 or 255, raises BacnetProtocolError (VALUE_OUT_OF_RANGE)
        and nothing is registered; wrong shapes raise TypeError or
        ValueError."""
        ...
    def add_schedule(
        self,
        instance: int,
        name: str,
        *,
        weekly_schedule: Optional[list[list[TimeValue]]] = None,
        exception_schedule: Optional[list[SpecialEvent]] = None,
        effective_period: Optional[tuple[BACnetDate, BACnetDate]] = None,
        write_every_scheduled_action: bool = False,
    ) -> None:
        """Add a Schedule object; Schedule_Default is NULL.

        The keywords take the forms typed reads of the properties give, so a
        read's ``.value`` builds the same Schedule: ``weekly_schedule`` seven
        days, Monday first, each a list of ``(time, value)`` pairs;
        ``exception_schedule`` a list of ``SpecialEvent`` mappings;
        ``effective_period`` a ``(start_date, end_date)`` pair, each date
        specific or wholly unspecified (the default covers every date). What
        the Schedule refuses, such as a time given twice in a day, a value
        that isn't primitive or a priority outside 1 to 16, raises
        BacnetProtocolError and nothing is registered.

        ``write_every_scheduled_action`` sets Write_Every_Scheduled_Action,
        which protocol revision 24 added: with it True the Schedule writes
        its references each time another time-value or Schedule_Default
        comes into effect, a clock change included, even when the value is
        the one already written (a NULL entry is an action too: one that
        hands control to Schedule_Default writes it again, and an
        exception's NULL that hands control back to a weekly entry already
        in effect writes that entry's value again, so an exception made only
        of NULLs rewrites the weekly value at each of its entries); False
        writes only a change of value. A
        server claiming 24 serves the property (False unless set, and
        writable); below 24 it has none, and True raises ValueError naming
        24."""
        ...
    def add_date_value(self, instance: int, name: str) -> None: ...
    def add_time_value(self, instance: int, name: str) -> None: ...
    def add_date_time_value(self, instance: int, name: str) -> None: ...
    def add_date_pattern_value(self, instance: int, name: str) -> None: ...
    def add_time_pattern_value(self, instance: int, name: str) -> None: ...
    def add_date_time_pattern_value(self, instance: int, name: str) -> None: ...

    # --- Notification/logging ---
    def add_notification_class(
        self,
        instance: int,
        name: str,
        notification_class: int = 0,
        storage_path: Optional[str] = None,
        *,
        recipients: Optional[list[Destination]] = None,
    ) -> None:
        """Add a Notification Class (Clause 12.21). With ``storage_path``, a
        Recipient_List or Description a client writes is kept in that file
        across restarts; a write that cannot be saved is refused with DEVICE /
        OPERATIONAL_PROBLEM and the old value stays, and a Description past
        16 KiB is refused with RESOURCES / NO_SPACE_TO_WRITE_PROPERTY. Without
        it they live in memory only.

        ``storage_path`` is a ``str``; a ``pathlib.Path`` raises TypeError, as
        for ``add_notification_forwarder``. Give each class a file of its own:
        the file names the class it belongs to, so one that holds another
        object's list, or anything this backend did not write, makes this call
        raise BacnetError (BacnetProtocolError for a saved list a client's write
        would be refused).

        ``recipients`` seeds Recipient_List with ``Destination`` mappings, in
        order, with the checks and errors ``add_notification_forwarder``'s
        ``recipients`` has: more than 32, or an address MAC past 18 octets,
        raises BacnetProtocolError, and nothing is registered. With
        ``storage_path``, a Recipient_List a client wrote, once saved, wins:
        until a write sets the list, the seed applies at every start and is
        not saved."""
    def add_notification_forwarder(
        self,
        instance: int,
        name: str,
        process_identifier_filter: Optional[int] = None,
        local_forwarding_only: bool = False,
        storage_path: Optional[str] = None,
        *,
        recipients: list[Destination] | None = None,
        port_filter: list[tuple[int, bool]] | None = None,
    ) -> None:
        """Add a Notification Forwarder (Clause 12.51) that sends the event
        notifications this server receives on to its Recipient_List and
        Subscribed_Recipients. ``process_identifier_filter=None`` forwards every
        process identifier. With ``storage_path``, Recipient_List,
        Subscribed_Recipients and a Description a client writes are kept in
        that file across restarts; a Description past 16 KiB is refused with
        RESOURCES / NO_SPACE_TO_WRITE_PROPERTY.

        ``recipients`` seeds Recipient_List in order; more than 32 destinations,
        or an address MAC past 18 octets, raises BacnetProtocolError, as a
        client's write would be refused. With ``storage_path``, a
        Recipient_List a client wrote, once saved, wins over the seed. ``port_filter`` serves Port_Filter as
        ``(port_id, enabled)`` pairs; the server receives through Port_ID 0.
        Without it Port_Filter is absent."""
    def add_trend_log(
        self,
        instance: int,
        name: str,
        buffer_size: int = 100,
        *,
        reference: tuple[ObjectIdentifier, PropertyIdentifier]
        | tuple[ObjectIdentifier, PropertyIdentifier, Optional[int]]
        | DeviceObjectPropertyReference
        | None = None,
        log_interval: int | None = None,
        logging_type: Literal["polled", "triggered", "cov"] | None = None,
        client_cov_increment: float | None = None,
        cov_resubscription_interval: int | None = None,
        start_time: tuple[tuple[int, int, int, int], tuple[int, int, int, int]] | None = None,
        stop_time: tuple[tuple[int, int, int, int], tuple[int, int, int, int]] | None = None,
        align_intervals: bool | None = None,
        interval_offset: int | None = None,
        storage_path: Optional[str] = None,
        clear_written_reporting: bool = False,
        total_record_count: int = 0,
    ) -> None:
        """Add a Trend Log (Clause 12.25) that the server polls, triggers or
        logs by COV (before starting).

        ``reference`` sets Log_DeviceObjectProperty, one element in any form
        ``add_trend_log_multiple`` takes for ``members``. ``log_interval``,
        ``start_time``, ``stop_time``, ``align_intervals`` and
        ``interval_offset`` are as there. ``logging_type`` ``"polled"`` with
        no ``log_interval`` takes a one-minute interval; ``"triggered"``
        zeroes Log_Interval and makes it read-only, so a ``log_interval``
        with it raises BacnetProtocolError (WRITE_ACCESS_DENIED); ``"cov"``
        zeroes it too, and a nonzero ``log_interval`` then turns the log back
        to polled (Clause 12.25.9). Any other string raises ValueError, and
        so does ``"polled"`` with ``log_interval=0``, a pair that would make a
        COV log; ``log_interval=0`` alone leaves the new log polled and idle.

        While COV, the poller looks at the referenced property of this
        device on each pass and logs it, with its object's Status_Flags,
        whenever it changes as a COV notification would report it. Enable
        turned off and on again within one pass (about 100 ms) isn't seen.
        ``client_cov_increment`` (a REAL) is the increment a numeric value is
        held to; None, the default, is NULL: the object's own COV_Increment
        for a numeric Present_Value, any change otherwise. A negative or
        non-finite one raises BacnetProtocolError (VALUE_OUT_OF_RANGE).
        ``cov_resubscription_interval`` is in seconds, nonzero; it is served
        but unused, since the server doesn't subscribe to other devices: a
        reference to one logs a single OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED
        failure.

        Log_DeviceObjectProperty reads as one
        ``device_object_property_reference`` value whose mapping includes all
        four keys; while unset its object is Analog Input
        4194303's Present_Value, and writing a reference to instance 4194303
        unsets it. A null written to it succeeds and changes nothing.

        ``total_record_count`` seeds Total_Record_Count, an Unsigned32, so
        the log's first record is numbered one past it: seeded at
        4294967294, records number 4294967295, then 1, 2 and on, which lets
        a reader's handling of the wrap be tested. Out of range raises
        OverflowError.

        ``storage_path`` keeps the log in files, as on
        ``add_trend_log_multiple``. A Client_COV_Increment or
        COV_Resubscription_Interval written over the network, or with
        ``write_property_local``, is saved too, and refused when it can't be;
        once saved it wins over ``client_cov_increment`` and
        ``cov_resubscription_interval`` at every later start.
        ``clear_written_reporting=True`` drops the saved writes first, so
        the keywords apply again. Unwritten, they apply on every start.
        """
        ...
    def add_trend_log_multiple(
        self,
        instance: int,
        name: str,
        buffer_size: int = 100,
        *,
        members: Optional[
            list[
                tuple[ObjectIdentifier, PropertyIdentifier]
                | tuple[ObjectIdentifier, PropertyIdentifier, Optional[int]]
                | DeviceObjectPropertyReference
            ]
        ] = None,
        log_interval: int | None = None,
        logging_type: Literal["polled", "triggered"] | None = None,
        start_time: tuple[tuple[int, int, int, int], tuple[int, int, int, int]] | None = None,
        stop_time: tuple[tuple[int, int, int, int], tuple[int, int, int, int]] | None = None,
        align_intervals: bool | None = None,
        interval_offset: int | None = None,
        storage_path: Optional[str] = None,
        clear_written_reporting: bool = False,
        total_record_count: int = 0,
    ) -> None:
        """Add a Trend Log Multiple (Clause 12.30) that the server polls or
        triggers, logging one value per member in each record.

        ``members`` fills Log_DeviceObjectProperty in order, each an
        ``(object, property)`` or ``(object, property, array_index)`` tuple
        or a ``DeviceObjectPropertyReference`` mapping; one naming this
        server's Device is kept in its local form. More than 64 raises
        BacnetProtocolError (NO_SPACE_TO_WRITE_PROPERTY), and a
        ``device_identifier`` that isn't a Device raises ValueError.
        ``log_interval`` is in hundredths of a second. ``logging_type``
        ``"polled"`` with no ``log_interval`` takes a one-minute interval;
        ``"triggered"`` zeroes Log_Interval and makes it read-only, so a
        ``log_interval`` with it raises BacnetProtocolError
        (WRITE_ACCESS_DENIED). ``"cov"`` raises BacnetProtocolError
        (VALUE_OUT_OF_RANGE), as a client's write of COV does, since a Trend
        Log Multiple never logs by COV; any other string raises ValueError. With neither, Log_Interval stays 0 and
        nothing is polled.

        ``start_time`` and ``stop_time`` bound when records are kept, each a
        ``((full_year, month, day, day_of_week), (hour, minute, second,
        hundredths))`` pair: every field 255 leaves that side open, 255
        seconds or hundredths count as zero, and anything else that isn't an
        actual date and time raises BacnetProtocolError (VALUE_OUT_OF_RANGE). Records are kept from the
        start up to, not including, the stop, and each opening and closing
        is logged. ``align_intervals`` aligns a polled log's acquisitions to
        the clock when Log_Interval divides a day, shifted by
        ``interval_offset`` hundredths (modulo Log_Interval).

        Peers can write each of these. To ask a triggered log for one
        record, write Trigger TRUE, from a peer or with
        ``write_property_local``; it reads TRUE until the poller acquires
        the record. Read the records with ``read_range``.

        ``total_record_count`` seeds Total_Record_Count as on
        ``add_trend_log``.

        ``storage_path`` keeps the log in ``<storage_path>.slot0``,
        ``.slot1``, ``.journal`` and ``.lock``. It is a ``str``; a
        ``pathlib.Path`` raises TypeError. Each record is appended to the
        journal as the log takes it, and the journal is synchronized every
        100 records or, while the log changes, once a minute, and once more
        at ``stop()``: a power loss costs at most about a minute of records,
        and a process that dies loses only the few records not yet written.
        Storage that fails is retried with the whole log. One process opens
        a log at a time; back the four files up and restore them together,
        with the server stopped. Files that 0.16 wrote are upgraded at the
        first open, and 0.16 then refuses them. A log reopened
        from those files serves its saved records, Total_Record_Count,
        BUFFER_READY counts and Notification_Threshold, Enable,
        Stop_When_Full and every setting a peer can write, Notification_Class,
        the other reporting settings and Description among them
        (``clear_written_reporting=True`` drops those first, as on
        ``add_trend_log``; a Description past 16 KiB is refused with
        RESOURCES / NO_SPACE_TO_WRITE_PROPERTY), and appends one
        LOG_INTERRUPTED record to mark the restart (none when it reopens full
        and stopped); the saved state wins over the keyword arguments.
        ``buffer_size`` wins over the saved Buffer_Size: a smaller one keeps
        the newest records. A durable Trend Log Multiple holds at most 15848
        records (178426 for an Event Log, 828251 for a Trend Log); a larger
        ``buffer_size``, or files that can't be read, that another process
        has open or that hold another object's state, raise BacnetError. To
        tell whether a log will
        reopen, check before the call whether either slot file exists and is
        not empty: a first start that was cut short can leave both empty. The
        files outlive the log: one added again on them reopens. One log has
        the files open at a time; ``await server.stop()`` lets go of them,
        so a server built after it can add the log again at once. A stopped
        server's logs store nothing more.
        """
        ...
    def add_event_log(
        self,
        instance: int,
        name: str,
        buffer_size: int = 100,
        log_received_notifications: bool = False,
        *,
        storage_path: Optional[str] = None,
        clear_written_reporting: bool = False,
        total_record_count: int = 0,
    ) -> None:
        """Register an Event Log of ``buffer_size`` records before start().

        The log records each event notification the server builds. With
        ``log_received_notifications`` it also records the Confirmed and
        UnconfirmedEventNotifications the server receives, unicast or
        broadcast, as they decoded; each source is held to a few records a
        second, and the rest show in ``event_notification_counters()`` as
        ``received_not_logged``.

        The log reports BUFFER_READY to its Notification Class once its
        Notification_Threshold is set (zero, the default, reports nothing);
        write it and Notification_Class with ``write_property_local`` or
        from a peer.

        ``total_record_count`` seeds Total_Record_Count as on
        ``add_trend_log``; BUFFER_READY counts from the seeded value.

        ``storage_path`` keeps the log in files, as on
        ``add_trend_log_multiple``, Notification_Class, the other reporting
        settings and Description a write set included; such a write is
        refused when it can't be saved, and ``clear_written_reporting=True``
        drops them first, as on ``add_trend_log``. ``log_received_notifications`` isn't
        saved and applies on every start.
        """
        ...
    def add_audit_log(
        self,
        instance: int,
        name: str,
        storage_path: str,
        buffer_size: int = 100,
        allow_unlocked_storage: bool = False,
    ) -> None:
        """Register an Audit Log kept in files beside storage_path.

        The log keeps two image slots (the files 0.16 wrote, which open as
        they are and are then written again in a form 0.16 refuses), a
        journal, and a lock file it holds while open, so a second opener is
        refused. Each record is synchronized before it is served or
        acknowledged. On a file system without file locks, registration
        raises BacnetError unless allow_unlocked_storage is True.
        """
        ...
    def add_device_binding(self, device_instance: int, address: str) -> None:
        """Register a direct B/IP (IPv4) Device binding on a transport="bip" server.

        Accept IPv4:port or exactly six hex bytes (four IPv4 octets and two port octets).
        Other transports or parsed address lengths raise ValueError without retention.
        The shared parser's broader grammar remains available to other APIs, not bindings.
        Invalid instance/address or duplicate Device raises ValueError. No overwrite,
        routing or discovery. Syntax validation precedes the state check: once a
        start has taken the objects and while the server runs, parseable calls
        raise RuntimeError before the transport/shape checks. Bindings persist
        across runs: after stop() the call works again, and adding a binding
        still held raises ValueError. start() refuses a binding at a
        broadcast or other group address of the link (a multicast address,
        255.255.255.255, or the broadcast IP at another port), raising BacnetError
        naming the device and the address; bind each device at its unicast address.
        """
        ...
    def configure_audit_log_parent(
        self, instance: int, *, parent_device_instance: int, parent_audit_log_instance: int
    ) -> None:
        """Set a registered Audit Log's remote parent; valid pre-start calls replace it.

        Identifiers are integers in 0..=4194303, not bool. Invalid/missing/duplicate
        local logs or a local parent Device raise ValueError without mutation.
        Startup revalidates local identity. Once a start has taken the objects
        and while the server runs it raises RuntimeError. The parent persists
        across runs with its log instance: the log added again after stop()
        gets it at the next start and forwards, with no second call. No call
        clears it. Only the selected inbound sink forwards,
        using a configured direct B/IP binding with the existing one-attempt confirmed
        policy, never deletion or a durable queue. IPv6/SC/MS/TP forwarding is not exposed.
        """
        ...
    def configure_audit_notification_sink(
        self, instance: int, *, policy: Literal["deny_all", "allow_all"]
    ) -> None:
        """Select one registered Audit Log before start(); omission denies receipt.

        Invalid policy/instance, missing or duplicate log raises ValueError without
        mutation. Startup revalidates before transport preparation/registration
        transfer. Once a start has taken the objects and while the server runs
        it raises RuntimeError. The sink persists across runs: a restart needs
        its Audit Log added again, or start() raises ValueError ("no pending
        Audit Log object with instance N"). Payload Source_Device and
        Target_Device remain peer-reported, not verified origin. No Python callbacks.
        """
        ...
    def add_audit_reporter(self, instance: int, name: str, *, audit_level: Literal["none", "audit_config", "audit_all"] | None = None, auditable_operations: int | None = None, issue_confirmed_notifications: bool = False) -> None:
        """Add an Audit Reporter before start().

        A target Reporter is added by ``instance`` and ``name`` alone:
        ``configure_audit_reporters`` selects it and gives it its settings.

        The Reporter a ``BACnetNode``'s ``source_audit_reporter`` names,
        which reports what the node itself sends, gets its settings here,
        as on the endpoint classes: ``audit_level`` and
        ``auditable_operations`` (bit n for AuditOperation n), which it
        needs, and ``issue_confirmed_notifications``. Nothing changes them
        later, and an added object can't be taken back, so this call raises
        ValueError for that Reporter without both, with nothing added;
        ``audit_level="none"`` is a choice, and records nothing. After
        ``close()`` give them again with the Reporter.

        ValueError for any other Reporter given one of the three, since
        nothing would audit by it: a target Reporter's settings come from
        ``configure_audit_reporters``. On a standalone ``BACnetServer``, and
        on a node without ``source_audit_reporter``, that is every one.
        """
        ...
    def configure_audit_recipient(self, recipient: AuditRecipientInput, *, audit_level: Literal["default", "none", "audit_config", "audit_all"] | None = None, auditable_operations: int | None = None) -> None:
        """Provision the copied Device-owned recipient before startup.

        Accepts a concrete remote Device (not instance 4194303), or a supported
        direct unicast IPv4 BACnetAddress on B/IP. The selected target Reporter
        requires provision even at Audit_Level NONE. Add Device routes with
        add_device_binding independently. Missing Device routes start with
        CONFIGURATION_ERROR; live changes require usable old and new routes.
        A start reads it when it takes the objects; from then until stop() the
        call raises RuntimeError. The recipient persists across runs and may
        change after stop(); no call clears it. Use Device property writes after start for atomic
        old/new delivery. No NULL recipient sentinel.

        The Device serves Audit_Level and Auditable_Operations beside the
        recipient, both writable. audit_level and auditable_operations take
        the forms add_analog_value takes; each left out keeps its default:
        "default", which inherits the Reporter's level, and every operation
        but READ, NOTIFICATION and SUBSCRIPTION.

        ValueError on a node with ``source_audit_reporter``: its Device's one
        recipient is the node's ``audit_recipient``.
        """
        ...
    def configure_audit_reporters(self, reporters: list[AuditReporterConfiguration]) -> None:
        """Replace the complete target Reporter set before start (one through 64).

        Each configuration identifies a registered concrete Reporter (0..4194302).
        Invalid instance values (including bool and non-int), duplicate identities,
        invalid settings or missing objects raise ValueError. Wrong container types
        and wrong types for other setting fields raise TypeError. The entire input
        is copied and validated before pending changes. Once a start has taken
        the objects and while the server runs it raises RuntimeError. The
        settings persist across runs: a restart needs each configured Reporter
        added again, which gets them at the next start; otherwise start() raises
        ValueError ("no pending Audit Reporter object with instance N"). No call
        clears them.
        Omitted optional fields reset to catch-all selectors, all priorities and
        absent delay/control properties. maximum_send_delay accepts None or an
        integer 0..3600: zero exposes immediate Maximum_Send_Delay/Send_Now;
        positive values enable bounded ordinary target batching. Bool/non-integer
        delay raises TypeError; an integer outside unsigned32 raises
        OverflowError and one past 3600 ValueError. An ``instance``,
        ``auditable_operations`` or ``audit_priority_filter`` outside its
        integer type (unsigned32, unsigned64, unsigned16) raises OverflowError
        too.
        Enabled nominal overlaps expose CONFIGURATION_ERROR on every affected
        Reporter's RELIABILITY; the lowest instance emits, before operation filters.
        Empty/all-None selectors select no nominal targets. Mandatory Reporter
        writes and Device recipient changes have separate bounded capture rules.
        All Reporters use the one provisioned Device recipient and share the same
        64-operation admission budget. Source reporting remains exactly one.

        ValueError on a node with ``source_audit_reporter``, which can't have
        target Audit beside it: its Device has one Audit recipient.
        """
        ...

    # --- Control/PID ---
    def add_loop(
        self,
        instance: int,
        name: str,
        output_units: EngineeringUnits | int = 62,
        *,
        controlled_variable_units: Optional[EngineeringUnits | int] = None,
        proportional_constant_units: Optional[EngineeringUnits | int] = None,
        integral_constant_units: Optional[EngineeringUnits | int] = None,
        derivative_constant_units: Optional[EngineeringUnits | int] = None,
        priority_for_writing: Optional[int] = None,
    ) -> None:
        """Add a Loop (PID) object to the server (before starting).

        The keyword arguments set rows that are read-only over the network:
        Controlled_Variable_Units and the three gain units rows (NO_UNITS when
        omitted) and Priority_For_Writing (16 when omitted). Units above 65535
        or a priority outside 1..=16 raise BacnetProtocolError with
        VALUE_OUT_OF_RANGE; a priority outside 0..=255 raises OverflowError.
        Peers can write Action (DIRECT until written).

        Controlled_Variable_Reference and Manipulated_Variable_Reference read
        as a ``tagged`` value holding the context-tagged reference; while
        unset they name instance 4194303 (an Analog Input and an Analog Output
        respectively), and writing a reference to that instance unsets them.
        A null written to any Loop reference succeeds and changes nothing.
        """
        ...
    def add_command(
        self,
        instance: int,
        name: str,
        *,
        action: Optional[list[list[ActionCommand]]] = None,
        action_text: Optional[list[str]] = None,
    ) -> None:
        """Add a Command object; writing N to its Present_Value runs action[N-1].

        ``action_text`` serves Action_Text and needs one text per list. A
        command whose ``device_identifier`` isn't a Device raises ValueError.
        A priority outside 1..=16, a value with no encoding, or a text count
        that differs from the list count raises BacnetProtocolError with
        VALUE_OUT_OF_RANGE.
        """
        ...
    def add_timer(
        self,
        instance: int,
        name: str,
        *,
        state_change_values: Optional[list[Optional[PropertyValue]]] = None,
        references: Optional[
            list[
                tuple[ObjectIdentifier, PropertyIdentifier]
                | tuple[ObjectIdentifier, PropertyIdentifier, Optional[int]]
                | DeviceObjectPropertyReference
            ]
        ] = None,
        priority_for_writing: Optional[int] = None,
        storage_path: Optional[str] = None,
        clear_written_config: bool = False,
    ) -> None:
        """Add a Timer object.

        With ``state_change_values`` or ``references`` the Timer serves
        State_Change_Values, List_Of_Object_Property_References and
        Priority_For_Writing, and each transition writes its entry of
        ``state_change_values`` to every reference at
        ``priority_for_writing`` (16 when omitted). The seven entries run from
        IDLE_TO_RUNNING to EXPIRED_TO_RUNNING; ``None`` writes nothing and a
        NULL relinquishes. References take the ``add_channel`` members shape.
        A wrong entry count, or ``priority_for_writing`` without either of
        the other two, raises ValueError, a non-primitive entry TypeError,
        and a priority outside 1..=16 BacnetProtocolError with
        VALUE_OUT_OF_RANGE.

        With ``storage_path`` the Timer keeps in that file what a peer writes
        to State_Change_Values, List_Of_Object_Property_References (with
        Priority_For_Writing), Default_Timeout and Description, and a saved
        write wins over the keywords at the next start; such a write is refused when it can't
        be saved, and a Description past 16 KiB is refused with RESOURCES /
        NO_SPACE_TO_WRITE_PROPERTY. ``clear_written_config=True`` drops what
        was saved first, so the keywords apply again. A file that doesn't
        load raises BacnetError.
        """
        ...
    def add_load_control(
        self,
        instance: int,
        name: str,
        *,
        shed_levels: Optional[Sequence[tuple[int, str]]] = None,
        shed: Optional[Callable[[ShedRequest], ShedStatus]] = None,
        stop: Optional[Callable[[], object]] = None,
        full_duty_baseline: Optional[float] = None,
        state_description: Optional[str] = None,
        agreed_duty_window: Optional[int] = None,
        storage_path: Optional[str] = None,
        clear_written_shed_levels: bool = False,
    ) -> None:
        """Add a Load Control object (#2479).

        ``shed_levels`` sets Shed_Levels and Shed_Level_Descriptions as
        ``(level, description)`` pairs in order of increasing shed; a level
        of 0, the no-shed level, raises BacnetProtocolError with
        VALUE_OUT_OF_RANGE. Clients may rewrite a level but not resize the
        array.

        ``shed`` is the application's route for the loads. The object calls
        it with a ``ShedRequest`` each time it looks at a request, on every
        write that changes it, on a change of its shed levels or baseline
        through ``set_load_control_shed_levels_local`` or
        ``set_load_control_full_duty_baseline_local``, and on the server's
        once-a-second pass while
        one is pending or under way, and it answers ``(progress, expected,
        actual)``: ``"waiting"``, ``"shedding"`` or ``"compliant"``, then
        the expected and actual levels as ``ShedLevel`` mappings in the
        requested choice. ``stop`` (optional, needs ``shed``) is called with
        no arguments once a request ``shed`` was asked about ends, removal
        of the object included, and when a start that asked fails or is
        cancelled. A start that fails keeps the request for the next start
        (#2752); a cancelled one drops the objects, so only the file a
        ``storage_path`` names keeps it. Make
        it idempotent: it may come with no loads shed, and twice with no
        ``shed`` between. Without ``shed`` nothing is shed: a request runs
        SHED_NON_COMPLIANT from Start_Time to its end.

        Both run with the server's object database locked: they must return
        at once, may not await, and may not start a binding operation (it
        raises RuntimeError), nor wait on the event loop or another thread
        for one. An exception, or an answer of another shape (a coroutine
        from either callable included, closed unawaited), is shown through
        ``sys.unraisablehook``; ``shed`` then counts as nothing shed, and the
        request ends anyway after ``stop``.
        A callable that isn't callable raises TypeError, and ``stop``
        without ``shed`` ValueError.

        ``full_duty_baseline`` (kilowatts, finite and not negative, or
        BacnetProtocolError) and ``state_description`` serve those optional
        properties, read-only; the baseline reaches ``shed`` as
        ``ShedRequest.full_duty_baseline``. ``agreed_duty_window`` (minutes,
        0 when omitted) is the Duty_Window a request takes when no client
        wrote one, and the one a finished request returns to.

        With ``storage_path`` the object keeps its shed request in that file
        (#2497): the request properties, the agreed Duty_Window, the shed
        state, Enable, and a Description and the Shed_Levels elements a
        client wrote (#2502). A rebuilt object looks at a request that was
        pending or being shed again, as though Start_Time had just been
        written, and calls ``shed`` for it; one that was being shed calls
        ``stop`` when it ends. A write that cannot be saved is refused with
        DEVICE / OPERATIONAL_PROBLEM. The shed levels, baseline and state
        description are configuration the file does not keep: give them as
        keywords at every start, so a restored request is put to ``shed``
        with them. A written Shed_Levels element wins over the
        ``shed_levels`` keyword's level for it, one past the end of the
        keyword's array is dropped, and ``set_load_control_shed_levels_local``
        drops them all; ``clear_written_shed_levels=True`` drops them first,
        so the keyword applies whole (a refused level raises with the file
        untouched; without ``storage_path`` the keyword does nothing).
        Without ``shed_levels`` the written ones
        are neither served nor dropped: the file keeps them for a start that
        gives the levels. The
        ``set_load_control_*_local`` methods work only once the server runs,
        after that first look, so use them for changes while it runs. Give
        each Load Control its own file; one that holds another object's
        request raises BacnetError.
        """
        ...
    def add_program(self, instance: int, name: str) -> None: ...

    # --- Lighting ---
    def add_lighting_output(
        self,
        instance: int,
        name: str,
        *,
        high_end_trim: Optional[float] = None,
        low_end_trim: Optional[float] = None,
        trim_fade_time: Optional[int] = None,
        color_reference: Optional[ObjectIdentifier] = None,
        color_override: Optional[bool] = None,
        override_color_reference: Optional[ObjectIdentifier] = None,
        tags: Optional[list[NameValue]] = None,
        profile_location: Optional[str] = None,
        profile_name: Optional[str] = None,
    ) -> None:
        """Add a Lighting Output object.

        Its Lighting_Command reads as a ``tagged`` value, and writes as
        ``application_data``, holding the context-tagged BACnetLightingCommand,
        operation NONE
        (``b"\\x09\\x00"``) until written. An ``octet_string`` or any other
        datatype is refused with INVALID_DATA_TYPE, and a command its operation
        can't take with VALUE_OUT_OF_RANGE. The object carries each command
        out: a fade or ramp puts its level in Present_Value at once and moves
        Tracking_Value there over time, with In_Progress showing FADE_ACTIVE
        or RAMP_ACTIVE; a step changes the level at once; and with
        Blink_Warn_Enable TRUE the warn commands hold the level for
        Egress_Time seconds before relinquishing or turning it off.

        A Present_Value or Relinquish_Default level above 0.0 and below 1.0
        is stored as 1.0, and one outside 0.0 to 100.0 is refused with
        VALUE_OUT_OF_RANGE, but for Present_Value's warn values -1.0 (WARN),
        -2.0 (WARN_RELINQUISH) and -3.0 (WARN_OFF). Tracking_Value reads the
        same level as Present_Value whenever no fade or ramp is running.

        ``high_end_trim`` and ``low_end_trim`` (1.0 to 100.0 percent) serve
        the trims that bound Tracking_Value, and with either one
        Trim_Fade_Time, set in milliseconds (0 to 86400000) by
        ``trim_fade_time``; without a trim none of the three rows is served.
        A value out of range raises BacnetProtocolError (VALUE_OUT_OF_RANGE).
        The colour keywords are as on ``add_binary_lighting_output``, and the
        profile keywords as on ``add_analog_input``. The trim and colour
        keywords need a server made with ``protocol_revision=24``
        (ValueError otherwise, #2846).
        """
        ...
    def add_binary_lighting_output(
        self,
        instance: int,
        name: str,
        *,
        color_reference: Optional[ObjectIdentifier] = None,
        color_override: Optional[bool] = None,
        override_color_reference: Optional[ObjectIdentifier] = None,
        tags: Optional[list[NameValue]] = None,
        profile_location: Optional[str] = None,
        profile_name: Optional[str] = None,
    ) -> None:
        """Add a Binary Lighting Output object.

        ``color_reference`` serves Color_Reference, the Color or Color
        Temperature object the output takes its colour from (instance
        4194303 names none). ``override_color_reference`` adds Color_Override
        and Override_Color_Reference, and ``color_override=True`` turns the
        override on; it needs an ``override_color_reference``, and both need
        a ``color_reference`` (ValueError otherwise). ``color_override=False``
        on its own means no override. A reference to another object type raises
        BacnetProtocolError (VALUE_OUT_OF_RANGE). All three rows take writes;
        ``lighting_color`` follows them. Profile keywords as on
        ``add_analog_input``. The three colour keywords need a server made
        with ``protocol_revision=24`` (ValueError otherwise, #2846).
        """
        ...
    def add_color(
        self,
        instance: int,
        name: str,
        *,
        present_value: Optional[tuple[float, float]] = None,
        default_color: Optional[tuple[float, float]] = None,
        storage_path: Optional[str] = None,
        clear_written_default: bool = False,
        value_source_tracking: bool = False,
        tags: Optional[list[NameValue]] = None,
        profile_location: Optional[str] = None,
        profile_name: Optional[str] = None,
    ) -> None:
        """Add a Color object: a CIE 1931 xy colour, D65 white
        ``(0.3127, 0.3290)`` unless ``present_value`` gives an ``(x, y)``
        pair, each 0.0 to 1.0 (BacnetProtocolError otherwise). It reads as a
        ``list`` of two ``real`` values. ``value_source_tracking`` serves
        Value_Source, the writer of the last Present_Value or Color_Command
        that set it. Profile keywords as on ``add_analog_input``.

        At start the server drives the output to ``default_color`` (D65
        unless given), at once, over any ``present_value``. ``(0.0, 0.0)``
        keeps the colour from before the restart instead, kept in
        ``storage_path`` (the file the object keeps Present_Value in); with
        nothing stored it keeps ``present_value``, and with neither,
        In_Progress reads NOT_CONTROLLED until a write drives the output.
        The file keeps a Default_Color written over the network too, which
        wins over ``default_color`` at the next start; such a write is
        refused when it can't be saved. ``clear_written_default=True`` drops
        a saved one first, so ``default_color`` applies again. The file
        keeps a Description a client writes as well, across restarts: it is
        saved before the write is answered, refused with DEVICE /
        OPERATIONAL_PROBLEM when it can't be, and refused with RESOURCES /
        NO_SPACE_TO_WRITE_PROPERTY past 16 KiB. ``clear_written_default``
        leaves a saved Description in place. A file that doesn't load
        raises BacnetError.

        The Color object type came with Protocol_Revision 24: on a server
        made without ``protocol_revision=24`` this raises ValueError, before
        any file is opened (#2846)."""
        ...
    def add_color_temperature(
        self,
        instance: int,
        name: str,
        *,
        present_value: Optional[int] = None,
        min_pres_value: Optional[int] = None,
        max_pres_value: Optional[int] = None,
        default_color_temperature: Optional[int] = None,
        storage_path: Optional[str] = None,
        clear_written_default: bool = False,
        value_source_tracking: bool = False,
        tags: Optional[list[NameValue]] = None,
        profile_location: Optional[str] = None,
        profile_name: Optional[str] = None,
    ) -> None:
        """Add a Color Temperature object: a correlated colour temperature in
        kelvin, 4000 unless ``present_value`` says otherwise.
        ``min_pres_value`` and ``max_pres_value`` narrow the 1000 to 30000
        range and come together (ValueError otherwise); ``present_value`` is
        clamped to them. A value out of range raises BacnetProtocolError.
        ``value_source_tracking`` is as on ``add_color``.
        ``default_color_temperature`` (4000 unless given, clamped to the
        limits), ``storage_path`` and ``clear_written_default`` work as on
        ``add_color``, with 0 keeping the temperature from before the
        restart; the file keeps a written Description the same way. It
        needs ``protocol_revision=24`` as ``add_color`` does (#2846)."""
        ...
    def add_channel(
        self,
        instance: int,
        name: str,
        channel_number: int,
        members: Optional[
            list[
                tuple[ObjectIdentifier, PropertyIdentifier]
                | tuple[ObjectIdentifier, PropertyIdentifier, Optional[int]]
                | DeviceObjectPropertyReference
            ]
        ] = None,
        execution_delay: Optional[list[int]] = None,
        control_groups: Optional[list[int]] = None,
        *,
        allow_group_delay_inhibit: bool = False,
        storage_path: Optional[str] = None,
        clear_written_config: bool = False,
    ) -> None:
        """Add a Channel; a write of its Present_Value is passed on to ``members``.

        ``channel_number`` (0..=65535) is the number a WriteGroup names. Each
        member is an ``(object, property)`` or ``(object, property,
        array_index)`` tuple for a property in this device, or a
        ``DeviceObjectPropertyReference`` mapping; one naming this server's
        Device is kept in its local form, and one naming another Device is
        written there through the server's device bindings
        (``add_device_binding`` or a heard I-Am). ``execution_delay`` holds
        one delay in milliseconds per member (zeros when omitted),
        ``control_groups`` the WriteGroup groups the Channel is in (``[0]``,
        none, when omitted), and ``allow_group_delay_inhibit`` lets a
        WriteGroup that asks for no delays skip them. All of them are
        writable over the network too.

        A wrong shape or type raises TypeError. An unknown or missing mapping
        key or a device that isn't a Device raises ValueError. A channel
        number outside unsigned16, or an index (a tuple's or a mapping's), a
        delay or a group outside unsigned32, raises OverflowError. A delay
        count that differs from the member count or an empty group list
        raises BacnetProtocolError with VALUE_OUT_OF_RANGE; more than
        1024 members or 64 groups, NO_SPACE_TO_WRITE_PROPERTY. Nothing is
        registered after any of them.

        With ``storage_path`` the Channel keeps in that file what a peer
        writes to its members, Execution_Delay, Channel_Number,
        Control_Groups, Allow_Group_Delay_Inhibit and Description, and each
        saved write wins over its argument at the next start; such a write is refused
        when it can't be saved, and a Description past 16 KiB is refused with
        RESOURCES / NO_SPACE_TO_WRITE_PROPERTY. ``clear_written_config=True``
        drops what was saved first, so the arguments apply again. A file
        that doesn't load raises BacnetError.
        """
        ...

    # --- Life safety ---
    def add_life_safety_point(self, instance: int, name: str) -> None: ...
    def add_life_safety_zone(self, instance: int, name: str) -> None: ...

    # --- Grouping/organization ---
    def add_group(
        self,
        instance: int,
        name: str,
        members: Optional[
            list[tuple[ObjectIdentifier, list[tuple[PropertyIdentifier, Optional[int]]]]]
        ] = None,
    ) -> None:
        """Group whose Present_Value is rebuilt from ``members`` on each read.

        ``members`` has the ``read_property_multiple`` spec shape and the
        endpoint ``add_group`` checks: a member with no properties, or one
        reporting a group's Present_Value, raises ValueError naming its
        position and the rule. Any property identifier is taken, those ASHRAE
        assigns above 4194303 included. Indexes outside unsigned32 raise
        OverflowError.
        """
        ...
    def add_global_group(
        self,
        instance: int,
        name: str,
        *,
        members: Optional[
            list[
                tuple[ObjectIdentifier, PropertyIdentifier]
                | tuple[ObjectIdentifier, PropertyIdentifier, Optional[int]]
                | DeviceObjectPropertyReference
            ]
        ] = None,
    ) -> None:
        """Add a Global Group object; ``members`` seeds Group_Members, in the
        form a typed read of it gives. A member naming this server's Device
        is stored in its local form, and a device identifier that isn't a
        Device raises ValueError."""
        ...
    def add_structured_view(self, instance: int, name: str) -> None: ...

    # --- Access control ---
    def add_access_door(
        self,
        instance: int,
        name: str,
        *,
        door_members: Optional[
            list[ObjectIdentifier | tuple[ObjectIdentifier, ObjectIdentifier]]
        ] = None,
        alarm_values: Optional[list[int]] = None,
        fault_values: Optional[list[int]] = None,
        masked_alarm_values: Optional[list[int]] = None,
        storage_path: Optional[str] = None,
        clear_written_reporting: bool = False,
    ) -> None:
        """Add an Access Door object to the server (before starting).

        ``door_members`` sets Door_Members, the objects that make up the door
        (read-only over the network). Each element is an ``ObjectIdentifier``
        in this device or a ``(device, object)`` pair of identifiers for one
        in another device. A pair whose device isn't a Device object
        identifier raises ValueError, and nothing is registered.

        ``alarm_values``, ``fault_values`` and ``masked_alarm_values`` set the
        starting Alarm_Values, Fault_Values and Masked_Alarm_Values, as
        BACnetDoorAlarmState numbers other than NORMAL (1 to 8, or 256 to
        65535); peers can write all three. Door_Alarm_State stays NORMAL or a member of the
        alarm or fault values, never a masked state: a simulated value
        outside them is refused, and masking the current state returns the
        door to NORMAL. An alarm value raises a CHANGE_OF_STATE alarm after
        Time_Delay, and a fault value makes Reliability MULTI_STATE_FAULT. Any
        other number, NORMAL (0) included, raises BacnetProtocolError with
        VALUE_OUT_OF_RANGE, and nothing is registered.

        ``storage_path`` and ``clear_written_reporting`` keep the reporting
        settings and Description a peer writes in that file, as on
        ``add_analog_input``, and the door's event algorithm parameters:
        Time_Delay, Time_Delay_Normal, Alarm_Values, Fault_Values and
        Masked_Alarm_Values. A list a peer wrote is served again after a
        restart, over its keyword here, and the door's event detection uses
        it; ``clear_written_reporting=True`` drops it, so the keyword
        applies again. A saved list is held to what a write is, so a file
        naming NORMAL or a number outside the enumeration raises
        BacnetError.
        """
        ...
    def add_access_credential(
        self,
        instance: int,
        name: str,
        *,
        assigned_access_rights: Optional[list[AssignedAccessRights]] = None,
        authorization_exemptions: Optional[list[int]] = None,
    ) -> None:
        """Configure a credential before starting; invalid input registers nothing.

        Assignments default to an empty array. Each mapping needs its reference
        and an actual bool enable flag. Missing/unknown keys or a non-Device
        device member raise ValueError; incorrect Python types raise TypeError.
        Wrong object kinds raise BacnetProtocolError PROPERTY/VALUE_OUT_OF_RANGE,
        except instance 4194303, the existing unused marker.

        Omitted/None exemptions leave the optional row absent; [] serves an
        empty row. Integers 0..6 and 64..255 are accepted by the Rust setter.
        Bool/non-int elements raise TypeError; values outside u32 raise
        OverflowError; reserved values within u32 raise BacnetProtocolError
        PROPERTY/VALUE_OUT_OF_RANGE. Value 2 exempts this rights criterion only.
        """
        ...
    def evaluate_access_rights(
        self,
        credential: ObjectIdentifier,
        point: ObjectIdentifier,
    ) -> Awaitable[AccessRightsEvaluation]:
        """Inspect the native local rights stage (Clause 12.34.9.2).

        Returns a plain mapping. Every key is present; access_event and rule
        are None where inapplicable. A rule index is its one-based position
        in the positive/negative array. Unresolved assignments retain their
        original one-based indices, order, duplicates and device references;
        skipped entries do not compact later indices. Granted may coexist
        with unresolved rights; exempt has no unresolved entries.

        Granted means this stage passed, not final authorization. Exempt
        applies only to this criterion (Clause 12.35.25). The denial event
        is evidence, not a recorded Access_Event. No remote reads, COV/event
        reports or physical actions occur. Credential validity, point health,
        threat, accompaniment, passback and occupancy remain separate checks.

        Requires a started server (RuntimeError otherwise). Missing or wrong
        object types raise BacnetProtocolError OBJECT/UNKNOWN_OBJECT, checking
        the credential first. Future unmapped result variants raise RuntimeError.
        """
        ...
    def add_access_point(
        self,
        instance: int,
        name: str,
        *,
        access_doors: Optional[
            list[ObjectIdentifier | tuple[ObjectIdentifier, ObjectIdentifier]]
        ] = None,
        number_of_authentication_policies: Optional[int] = None,
        authentication_policies: Optional[list[tuple[str, AuthenticationPolicy]]] = None,
        supported_authorization_modes: Optional[list[int]] = None,
        priority_for_writing: Optional[int] = None,
    ) -> None:
        """Add an Access Point object to the server (before starting).

        ``access_doors`` sets Access_Doors (read-only over the network), in the
        element forms ``add_access_door`` takes for ``door_members``. A pair
        whose device isn't a Device object identifier raises ValueError, and a
        reference to anything but an Access Door raises BacnetProtocolError
        with VALUE_OUT_OF_RANGE; either way nothing is registered.

        ``number_of_authentication_policies`` (1 when omitted, never 0) and
        ``priority_for_writing`` (16 when omitted, else 1 to 16; outside
        0..=255 OverflowError) set Number_Of_Authentication_Policies and
        Priority_For_Writing, which are read-only over the network. ``supported_authorization_modes`` lists
        the BACnetAuthorizationMode numbers the application carries out, the
        values a write of Authorization_Mode can take: AUTHORIZE (0) alone
        when omitted, and AUTHORIZE must be in any list given; proprietary
        modes run from 64 to 65535. A value outside those raises
        BacnetProtocolError with VALUE_OUT_OF_RANGE. Peers write
        Active_Authentication_Policy (1 to the policy count) and
        Authorization_Mode (one of the supported modes).

        ``authentication_policies`` sets Authentication_Policy_List and
        Authentication_Policy_Names as ``(name, policy)`` pairs, both
        read-only over the network, and the policy count to their number. A
        policy's entries name the Credential Data Inputs and the step each
        serves, from 1. An empty list, or more than 256 pairs, raises
        BacnetProtocolError with VALUE_OUT_OF_RANGE; an index or timeout
        outside 0..=4294967295 raises OverflowError. A policy with no
        entries, a reference to anything but a Credential Data Input, or
        indexes that don't start at 1 and climb by at most one is kept but
        can't be in effect: while it is, Active_Authentication_Policy reads 0
        until a peer writes a usable policy. While any such policy is listed,
        or the active policy is 0, Reliability reads CONFIGURATION_ERROR and
        the point takes no access events. A
        ``number_of_authentication_policies`` given as well is applied after
        and resizes both arrays, new policies empty and new names ``""``; it
        can be at most 256 with the pairs (VALUE_OUT_OF_RANGE above).
        """
        ...
    def add_access_rights(
        self,
        instance: int,
        name: str,
        *,
        positive_access_rules: Optional[list[AccessRule]] = None,
        negative_access_rules: Optional[list[AccessRule]] = None,
        enable: bool = True,
        accompaniment: Optional[
            ObjectIdentifier | tuple[ObjectIdentifier, ObjectIdentifier]
        ] = None,
        storage_path: Optional[str] = None,
    ) -> None:
        """Add an Access Rights object to the server (before starting).

        ``positive_access_rules`` and ``negative_access_rules`` set the two
        rule arrays as ``AccessRule`` mappings, and ``enable`` sets Enable
        (``PropertyIdentifier.ENABLE``, property 133), whose FALSE
        disables every rule. Peers can write all three over the network. A
        wrong shape or type raises TypeError, an unknown or missing key or a
        device that isn't a Device raises ValueError, and a location naming
        anything but an Access Point or Access Zone raises BacnetProtocolError
        with VALUE_OUT_OF_RANGE, and so does a list of more than 1024 rules
        (NO_SPACE_TO_WRITE_PROPERTY). Nothing is registered after any of
        them. The server stores and serves the rules. Applications can call
        ``evaluate_access_rights`` to inspect the local rights stage.

        ``accompaniment`` serves the optional Accompaniment row: the Access
        Rights, Access Credential or Access User object that a second
        credential, presented with the first, has to match. It takes an
        ``ObjectIdentifier`` in this device or a ``(device, object)`` pair,
        as ``door_members`` does; instance 4194303 asks for no
        accompaniment. Left out, the object has no Accompaniment row and
        clients can't add one; once served, clients can write it. A pair
        whose device isn't a Device raises ValueError, and any other object
        type raises BacnetProtocolError with VALUE_OUT_OF_RANGE. A read
        gives the reference back in the form the keyword takes.

        With ``storage_path``, a rule array, Enable, Accompaniment or
        Description that a client writes is kept in that file across
        restarts, and wins over the keyword given for it at the next start,
        which is then checked but not applied; a saved Accompaniment is
        served even without the keyword. A Description past 16 KiB is
        refused with RESOURCES / NO_SPACE_TO_WRITE_PROPERTY.
        To lift a saved requirement, write the no-accompaniment reference
        (instance 4194303), which keeps the row; to drop the row, remove the
        storage file, which also drops the saved rules and Enable. A
        write that cannot be saved is refused with DEVICE /
        OPERATIONAL_PROBLEM and the old value stays. Without it, written
        values live in memory only. ``storage_path`` is a ``str``; a
        ``pathlib.Path`` raises TypeError. Give each object a file of its
        own: one that holds another object's state, or anything this backend
        did not write, makes this call raise BacnetError
        (BacnetProtocolError for a saved rule or Accompaniment the object
        would refuse).
        """
        ...
    def add_access_user(
        self,
        instance: int,
        name: str,
        *,
        credentials: Optional[
            list[ObjectIdentifier | tuple[ObjectIdentifier, ObjectIdentifier]]
        ] = None,
        members: Optional[
            list[ObjectIdentifier | tuple[ObjectIdentifier, ObjectIdentifier]]
        ] = None,
        member_of: Optional[
            list[ObjectIdentifier | tuple[ObjectIdentifier, ObjectIdentifier]]
        ] = None,
    ) -> None:
        """Add an Access User object to the server (before starting).

        ``credentials`` sets Credentials, the Access Credential objects the
        user holds, and ``members`` and ``member_of`` set Members and
        Member_Of, the Access Users one level below and above this one in a
        hierarchy of users. All three are read-only over the network and
        take the element forms ``add_access_door`` takes for
        ``door_members``. A pair whose device isn't a Device object
        identifier raises ValueError, and a reference to anything but an
        Access Credential in ``credentials``, or an Access User in the other
        two, raises BacnetProtocolError with VALUE_OUT_OF_RANGE; either way
        nothing is registered. A read of a list gives the references back in
        the forms the keywords take, or ``[]`` while it is empty.
        """
        ...
    def add_access_zone(
        self,
        instance: int,
        name: str,
        *,
        entry_points: Optional[
            list[ObjectIdentifier | tuple[ObjectIdentifier, ObjectIdentifier]]
        ] = None,
        exit_points: Optional[
            list[ObjectIdentifier | tuple[ObjectIdentifier, ObjectIdentifier]]
        ] = None,
        alarm_values: Optional[list[int]] = None,
        storage_path: Optional[str] = None,
        clear_written_reporting: bool = False,
    ) -> None:
        """Add an Access Zone object to the server (before starting).

        ``entry_points`` and ``exit_points`` set Entry_Points and Exit_Points,
        the Access Points leading into and out of the zone (read-only over
        the network), in the element forms ``add_access_door`` takes for
        ``door_members``. A pair whose device isn't a Device object
        identifier raises ValueError, and a reference to anything but an
        Access Point raises BacnetProtocolError with VALUE_OUT_OF_RANGE;
        either way nothing is registered. A read of either list gives the
        references back in the forms the keywords take.

        ``alarm_values`` sets the starting Alarm_Values, the occupancy states
        the zone reports with a CHANGE_OF_STATE alarm after Time_Delay, as
        BACnetAccessZoneOccupancyState numbers other than NORMAL (1 to 6, or
        64 to 65535); peers can write it too. Any other number, NORMAL (0)
        included, raises BacnetProtocolError with VALUE_OUT_OF_RANGE and
        ``first_failed_element_number`` naming it, from 1, and nothing is
        registered. Left out, the list starts empty.

        ``storage_path`` and ``clear_written_reporting`` keep the reporting
        settings and Description a peer writes in that file, as on
        ``add_analog_input``, and the zone's event algorithm parameters:
        Time_Delay, Time_Delay_Normal and Alarm_Values. A list a peer wrote
        is served again after a restart, over ``alarm_values`` here, and
        the zone's event detection uses it;
        ``clear_written_reporting=True`` drops it, so the keyword applies
        again. A saved list is held to what a write is, so a file naming
        NORMAL or a number outside the enumeration raises BacnetError.
        """
        ...
    def add_credential_data_input(
        self,
        instance: int,
        name: str,
        *,
        supported_formats: Optional[
            list[tuple[int | tuple[int, int | None, int | None], int]]
        ] = None,
    ) -> None:
        """Add a Credential Data Input object to the server (before starting).

        ``supported_formats`` sets Supported_Formats and
        Supported_Format_Classes (read-only over the network) as
        ``(format, format_class)`` pairs. A format is a
        BACnetAuthenticationFactorType number, or a
        ``(format_type, vendor_id, vendor_format)`` triple whose vendor
        members may each be None (absent), as a read gives them; a CUSTOM
        format (2) needs both. A format outside the closed production, a CUSTOM
        format without its vendor members or a nonzero vendor member on
        another format raises BacnetProtocolError with VALUE_OUT_OF_RANGE; a
        vendor member above 65535 raises OverflowError. While Out_Of_Service is TRUE a client's simulated
        Present_Value must name one of these formats with its class, or be
        the UNDEFINED or ERROR factor with class 0.
        """
        ...
    def add_alert_enrollment(
        self,
        instance: int,
        name: str,
        initial_source: ObjectIdentifier,
        *,
        storage_path: Optional[str] = None,
        clear_written_reporting: bool = False,
    ) -> None:
        """Add an Alert Enrollment to the server (before starting).

        ``storage_path`` and ``clear_written_reporting`` keep the reporting
        settings and Description a peer writes in that file, as on
        ``add_analog_input``.
        """
        ...
    def add_event_enrollment(
        self,
        instance: int,
        name: str,
        event_type: EventType = ...,
        *,
        object_property_reference: tuple[ObjectIdentifier, PropertyIdentifier]
        | tuple[ObjectIdentifier, PropertyIdentifier, Optional[int]]
        | DeviceObjectPropertyReference
        | None = None,
        event_parameters: Optional[PropertyValue] = None,
        fault_parameters: Optional[PropertyValue] = None,
        time_delay_normal: Optional[int] = None,
        storage_path: Optional[str] = None,
        clear_written_reporting: bool = False,
    ) -> None:
        """Add an Event Enrollment (Clause 12.12) to the server (before starting).

        Event_Type follows Event_Parameters: it reads NONE while they are
        unset (the ``none`` alternative) and the written algorithm's type
        after. ``event_type`` only applies to the legacy octet-string
        Event_Parameters, which name no algorithm: it is the algorithm they
        run and the Event_Type served while they are held.

        Object_Property_Reference, read-only to peers, reads as one typed
        ``device_object_property_reference`` mapping. It names Analog Input
        4194303's Present_Value while the enrollment has no reference.
        Fault_Parameters reads as the context-tagged ``none`` choice while no
        fault algorithm is set, and writing that clears it; a null written to
        it succeeds and changes nothing.

        ``storage_path`` and ``clear_written_reporting`` keep the reporting
        settings and Description a peer writes in that file, as on
        ``add_analog_input``. The file keeps a written Event_Parameters,
        Fault_Parameters and Time_Delay_Normal too, and the restarted
        enrollment is evaluated with them: Event_Type and Fault_Type follow
        the restored parameters. Time_Delay is a member of
        Event_Parameters and is kept with them. With ``storage_path``,
        Event_Parameters or Fault_Parameters whose encoding is past 64 KiB
        are refused with NO_SPACE_TO_WRITE_PROPERTY; without it the
        enrollment takes them as before.

        ``object_property_reference`` names the property the enrollment
        monitors, as an ``(object, property)`` or ``(object, property,
        array_index)`` tuple or a ``DeviceObjectPropertyReference`` mapping,
        the forms ``add_trend_log`` takes for ``reference``. Peers can't
        write it, so it applies at every start and is never saved; without
        it the enrollment monitors nothing.

        The parameter keywords configure those three (#2426):
        ``event_parameters`` and ``fault_parameters``, each a
        ``PropertyValue`` in the form ``write_property_local`` takes for the
        property (the encoding through ``PropertyValue.application_data``,
        or a value a read of the property returned), and
        ``time_delay_normal`` (seconds). None leaves the enrollment's
        default. Each value is checked as a write of the property is, and
        one the enrollment refuses raises BacnetProtocolError, such as
        octets that aren't one whole parameter value. A negative delay
        raises OverflowError. A keyword value is not held to the 64 KiB
        cap, which only a saved write meets. The keywords apply before storage attaches,
        so they are never saved: a value a peer wrote and the file holds is
        served over its keyword, and the keyword applies again on a start
        that passes ``clear_written_reporting=True``. A
        ``write_property_local`` of a parameter after the builder call is
        kept like a peer's write.
        """
        ...

    # --- Building/transportation ---
    def add_elevator_group(
        self,
        instance: int,
        name: str,
        machine_room_id: Optional[ObjectIdentifier] = None,
        *,
        members: Optional[list[ObjectIdentifier]] = None,
    ) -> None:
        """Add an Elevator Group; machine_room_id must be a Positive Integer Value.

        members fills Group_Members with lifts or escalators; any other
        object type raises BacnetProtocolError (VALUE_OUT_OF_RANGE).
        Group_Mode, Landing_Calls and Landing_Call_Control are served only
        while one member is a Lift.
        """
        ...
    def add_escalator(self, instance: int, name: str) -> None: ...
    def add_lift(self, instance: int, name: str, num_floors: int) -> None: ...
    def add_staging(
        self,
        instance: int,
        name: str,
        present_value: float,
        min_present_value: float,
        units: EngineeringUnits | int,
        priority_for_writing: int,
        stages: list[tuple[float, list[bool], float]],
        target_references: list[ObjectIdentifier],
        stage_names: list[str] | None = None,
    ) -> None:
        """Add a validated local-target Staging object before start()."""

    # --- Averaging ---
    def add_averaging(
        self,
        instance: int,
        name: str,
        *,
        window_interval: int | None = None,
        window_samples: int | None = None,
    ) -> None:
        """Add an Averaging object before start().

        ``window_interval`` sets Window_Interval in seconds (900 when omitted)
        and ``window_samples`` sets Window_Samples (15 when omitted). Peers
        can write both, and each write discards the samples. An interval of 0,
        or a sample count of 0 or above 1440, raises VALUE_OUT_OF_RANGE.

        Object_Property_Reference reads as one
        ``device_object_property_reference`` value whose mapping includes all
        four keys; while unset its object is Analog Input
        4194303's Present_Value, and writing a reference whose object or
        Device is at instance 4194303 unsets it. A null written to it succeeds
        and changes nothing.
        """

    # --- Value objects ---
    def add_integer_value(self, instance: int, name: str) -> None: ...
    def add_positive_integer_value(self, instance: int, name: str) -> None: ...
    def add_large_analog_value(self, instance: int, name: str) -> None: ...
    def add_character_string_value(self, instance: int, name: str) -> None: ...
    def add_octet_string_value(self, instance: int, name: str) -> None: ...
    def add_bit_string_value(self, instance: int, name: str) -> None: ...

    # --- Counters/accumulators ---
    def add_accumulator(
        self,
        instance: int,
        name: str,
        units: EngineeringUnits | int = 62,
        *,
        scale: float | int | None = None,
        prescale: Optional[tuple[int, int]] = None,
    ) -> None:
        """Add an Accumulator (Clause 12.61) to the server (before starting).

        ``scale`` sets Scale: a ``float`` is a float scale, sent as a
        single-precision REAL that multiplies Present_Value, and an ``int``
        an integer scale, the power of ten Present_Value is multiplied by.
        Left out, Scale is the float scale 1.0. ``prescale``, a
        ``(multiplier, modulo_divide)`` pair of unsigned32 values, serves the
        optional Prescale; left out, the object doesn't serve it and a read
        of it is UNKNOWN_PROPERTY. Both read back as these values (tags
        ``"scale"`` and ``"prescale"``). A bool or another type raises
        TypeError, an integer outside its type OverflowError, a float that
        isn't finite as a REAL or a ``prescale`` of another length
        ValueError; nothing is registered then.
        """
        ...
    def add_pulse_converter(self, instance: int, name: str, units: EngineeringUnits | int = 62) -> None:
        """Add a Pulse Converter (Clause 12.23) to the server (before starting).

        Input_Reference reads as a ``tagged`` value holding the
        context-tagged reference; while unset it reads as Accumulator
        4194303's Present_Value, and writing a reference to instance 4194303
        unsets it. A null written to it succeeds and changes nothing.
        While the reference names a missing object, or a property that isn't
        an Unsigned or INTEGER, Reliability reads CONFIGURATION_ERROR and
        Status_Flags FAULT; out of service, Reliability is writable for
        simulation. The running server counts each increase of the named
        property into Count at least once a second, across an Accumulator's
        wrap at Max_Pres_Value.
        """
        ...

    # --- Files/network ---
    def add_file(self, instance: int, name: str, file_type: str = "application/octet-stream") -> None: ...
    def set_file_access_method(self, /, instance: int, access_method: str) -> None:
        """Select ``"stream"`` or ``"record"`` on a pending built-in File.

        This synchronous operation is valid only before ``start()``. Select the
        access method before loading the corresponding payload; changing modes
        does not convert stream data to records or vice versa.
        """
        ...
    def set_file_data(self, /, instance: int, data: bytes) -> None:
        """Copy bytes into a pending stream-access built-in File before ``start()``."""
        ...
    def get_file_data(self, /, instance: int) -> bytes:
        """Return a fresh bytes copy from a pending stream File before ``start()``."""
        ...
    def set_file_records(self, /, instance: int, records: list[bytes]) -> None:
        """Copy records into a pending record-access built-in File before ``start()``."""
        ...
    def get_file_records(self, /, instance: int) -> list[bytes]:
        """Return a fresh list and fresh bytes from a pending record File before ``start()``."""
        ...
    def set_max_file_size(self, /, instance: int, max_octets: int) -> int:
        """Set and return the effective octet growth cap before ``start()``.

        The built-in File clamp is authoritative. This does not truncate
        preloaded content.
        """
        ...
    def set_max_record_count(self, /, instance: int, max_records: int) -> int:
        """Set and return the effective record growth cap before ``start()``.

        The built-in File clamp is authoritative. This does not truncate
        preloaded records.
        """
        ...
    def add_bip_network_port(self, instance: int, name: str, *, ip_address: str = "0.0.0.0", udp_port: int = 47808, network_number: int = 0, apdu_length: int = 1476, subnet_mask: str = "0.0.0.0", default_gateway: str = "0.0.0.0", dns_servers: Optional[list[str]] = None) -> None:
        """Add a configured, unbound IPV4 (B/IP) Network Port snapshot.

        Every configuration row is read-only and nothing binds a socket.
        Raises ValueError for an address that isn't IPv4 (``ip_address``,
        ``subnet_mask``, ``default_gateway`` or a DNS server);
        BacnetProtocolError for an instance outside 1..255, a
        ``network_number`` of 65535, an ``apdu_length`` under 50 or an empty
        ``dns_servers``; OverflowError for a number too large for its type;
        RuntimeError once the server has started.
        """
        ...
    def add_bip6_network_port(self, instance: int, name: str, *, ip_address: str = "::", udp_port: int = 47808, network_number: int = 0, apdu_length: int = 1476, prefix_length: int = 64, default_gateway: str = "::", dns_servers: Optional[list[str]] = None, multicast_address: str = "ff05::bac0", vmac: Optional[bytes] = None) -> None:
        """Add a configured, unbound IPV6 (B/IPv6) Network Port snapshot.

        The B/IPv6 counterpart of ``add_bip_network_port``: every row is
        read-only and nothing binds a socket. ``vmac`` is the 3-octet
        MAC_Address until a registered ``transport="ipv6"`` server publishes
        the VMAC it uses; ``multicast_address`` is the broadcast group.
        Raises ValueError for an address that isn't IPv6 or a ``vmac`` that
        isn't 3 octets; BacnetProtocolError for an instance outside 1..255,
        a ``network_number`` of 65535, an ``apdu_length`` under 50, an empty
        ``dns_servers``, a ``prefix_length`` outside 1..128, a
        ``multicast_address`` that isn't multicast or an IPv4-mapped
        ``ip_address``; OverflowError for a number too large for its type;
        RuntimeError once the server has started.
        """
        ...

    def add_sc_network_port(self, instance: int, name: str, *, network_number: int = 0, apdu_length: int = 1476, operational_certificate_file: int | None = None, issuer_certificate_files: tuple[int, int] | None = None, certificate_signing_request_file: int | None = None, hub: ScHub | None = None, hub_accept_uris: list[str] | None = None) -> None:
        """Add the server's BACnet/SC Network Port (#2852).

        Only for ``transport="sc"``: the port's VMAC is ``sc_vmac``. At
        start the port is lent the link's view, so its MAC_Address is the
        VMAC the link connected with, which a hub's duplicate refusal can
        change. Network_Type reads 64, a proprietary value, below protocol
        revision 24. From 24 the port also serves its certificate Files and
        a signing request, which peers the ``sc_port_change_policy`` allows
        can change and activate, and the server has one such port at most: a
        second raises ValueError.
        ``operational_certificate_file``, ``issuer_certificate_files`` and
        ``certificate_signing_request_file`` name the File instances the
        port's certificate rows point at: one, a pair and one, all four
        distinct, each left out keeping its default (4194299, (4194300,
        4194301) and 4194302). Raises ValueError on another transport,
        without a 6-byte ``sc_vmac`` and for a repeated or unaddressable
        File instance; BacnetProtocolError
        for a ``network_number`` of 65535 or an ``apdu_length`` under 50;
        RuntimeError once the server has started.

        ``hub``, a running ``ScHub`` this device hosts, is lent to the port
        as its hub function: the port serves the hub's connections
        (``ScHubFunctionConnection``) and the requests it refused
        (``ScFailedConnectionRequest``), and ``hub_accept_uris``, the URIs
        nodes reach the hub by (informational; at most 16 printable ASCII
        URIs of 256 octets, none with user information). The port gets a
        read-only view of the hub's records, never a way to change the hub.
        The view keeps that run's records: after the hub stops it serves
        them as ended, and a hub started again is not followed. The records
        are dated by the server's clock; a hub lent to two servers is dated
        by the clock of the server that lent it last. Every
        reader of the port learns the address, VMAC and device UUID of
        each node the hub accepted and of each peer it refused; a site that
        must not show them does not lend the hub. The rows are served at
        protocol revision 24; there, a port that lends a hub refuses every
        write to its certificate Files, whatever the policy says, since the
        hub runs on certificates of its own, the ones the ``ScHub`` was made
        with.
        Raises
        BacnetStateError (a RuntimeError) for a hub not running, and
        ValueError for ``hub_accept_uris`` without a hub or one the row
        can't show. A lend never waits for the hub, so a ``status()`` call
        in flight doesn't hold it up.
        """
        ...

    # --- Server lifecycle ---
    def start(self) -> Awaitable[None]:
        """Start the server and begin accepting BACnet requests.

        Every registration was checked at its ``add_*`` call, so the database
        takes them all. A refused start keeps them, with the forwarders' save
        counters, for the next call: a ``registered_network_port`` that names no port or
        differs from the transport's, an SC hub that refuses the dial, a
        Device that cannot be prepared (#2748), and a refusal from the Rust
        server's own start, such as a port already in use or start-up
        validation (#2752). A cancel gives the registrations back only
        before they reach the Rust server: an SC dial waits before that,
        while a B/IP, B/IPv6 or MS/TP start hands them over at once, so
        cancelling it once it runs drops them. What a cancelled start gives
        back returns when its future is dropped, so an immediate retry can
        raise "in progress" once. A running
        server raises RuntimeError; so do ``add_*``, ``set_file_*``, Audit
        selection and a second ``start()`` while a start is in progress. An endpoint's server
        (``await endpoint.server()``) raises RuntimeError: it started with its
        endpoint.

        A start takes the registered objects; after ``stop()``, add them
        again before the next start. The Audit configuration (recipient,
        Reporters and their settings, Audit Log parents, device bindings and
        sink) is not taken: it persists across runs and may change between
        them, and no call clears it. A restart therefore needs each configured
        Reporter and the sink's Audit Log added again; otherwise start()
        raises ValueError ("no pending Audit Reporter object with instance N",
        "no pending Audit Log object with instance N"). An Audit Log added
        again under its instance keeps its parent and forwards to it.
        """
        ...

    def stop(self) -> Awaitable[None]:
        """Join admitted work and release the owned transport. An endpoint's
        server (``await endpoint.server()``) raises RuntimeError: the
        endpoint's ``close()`` stops it.

        Cancelling the returned Future retains shutdown ownership. Call stop()
        again to join it; a cleanup error also retains the owner for retry.
        Local mutation is rejected once shutdown starts. Calls already running
        return first: a local write waiting for its event notifications (a
        Device recipient's I-Am) does so within cov_retry_timeout_ms. Other
        calls run beside such a write rather than waiting for it.

        A Notification Forwarder, Notification Class or Audit Log write staged
        for a request that stop() cut short is dropped, and stop() waits, with
        no limit, until every save those objects queued has run, so storage
        holds what they serve. While storage holds it up, a warning naming the
        objects still saving is logged after 5 s and every 30 s after that.

        A log that keeps its records in files lets go of them here, so the
        same files can be opened again when stop() returns. When a log's
        storage failed and could not be written again by then, the files
        may hold less than the log served: stop() still stops everything and
        frees the files, then raises BacnetError naming each such log.
        Call stop() again, which then returns, to finish the shutdown.
        """
        ...

    def local_address(self) -> Awaitable[str]:
        """Get the retained server instance's last bound address snapshot.

        B/IP gives ``"ip:port"``. B/IPv6 gives the VMAC peers address the
        server by, ``"bip6:0x0004D2"`` for ``device_instance=1234``: an ipv6
        server's VMAC is its device instance (Clauses U.1.3, H.7.2), and
        startup fails when another node on the link already uses it. MS/TP
        gives the station, SC the colon-hex VMAC.

        Available during interrupted shutdown; successful stop clears the
        instance and subsequent address queries raise RuntimeError.
        """
        ...

    def foreign_registration(
        self,
    ) -> Awaitable[Union[ForeignRegistrationStatus, Bip6ForeignRegistrationStatus]]:
        """How the foreign-device registration is going (#938), as for
        ``BACnetClient``. RuntimeError before start and after stop."""
        ...

    # --- Server-side property access ---
    def read_property(
        self,
        object_id: ObjectIdentifier,
        property_id: PropertyIdentifier,
        array_index: Optional[int] = None,
    ) -> Awaitable[PropertyValue]:
        """Read a property from a local object through the server's
        ReadProperty evaluator, the one network reads use.

        The result equals what a network ``read_property`` of the same
        property returns: a Group's Present_Value is rebuilt from its
        members, Device instance 4194303 names this server's Device, and the
        Device's COV subscription lists are live. Its Device_Address_Binding
        is a list with one ``"address_binding"`` element per device binding
        the server holds (each ``add_device_binding``, and each device that
        answered the server's own Who-Is, while heard from in the last ten
        minutes; an I-Am the server did not ask for lists nothing): a mapping of
        ``device_identifier``, ``network_number`` (0 on this network) and
        ``mac_address``. An unknown object or
        property raises ``BacnetProtocolError`` with the network error, and a
        Group whose member rows exceed ``rpm_max_result_elements`` raises
        ``BacnetAbortError`` (reason 9, OUT_OF_RESOURCES).
        """
        ...

    def write_property_local(
        self,
        object_id: ObjectIdentifier,
        property_id: PropertyIdentifier,
        value: PropertyValue,
        priority: Optional[int] = None,
        array_index: Optional[int] = None,
        *,
        source_object: Optional[ObjectIdentifier],
    ) -> Awaitable[None]:
        """Write locally with an explicit source: None selects the server Device.

        A source object must exist in the database. Tracked commands require a
        concrete server Device; corrections retain the original Device owner.
        The value is encoded and decoded as a network WriteProperty's would
        be, so any value a network write takes works, including whatever
        ``read_property`` returns, and array-index errors match the network's.
        """
        ...

    def lighting_color(
        self, object_id: ObjectIdentifier
    ) -> Awaitable[Optional[tuple[ObjectIdentifier, tuple[float, float] | int]]]:
        """The colour the lighting output ``object_id`` shows now: the
        Tracking_Value of the colour object its Color_Reference names, or its
        Override_Color_Reference while Color_Override is TRUE, so a colour
        fade shows as it runs.

        Returns ``(source, colour)``, the colour object's identifier and an
        ``(x, y)`` pair for a Color object or an ``int`` in kelvin for a
        Color Temperature object, or ``None`` when the output has no
        Color_Reference, the reference in use names no object (instance
        4194303), the server holds no colour object by that identifier, or
        that object reads In_Progress NOT_CONTROLLED (nothing has driven it).
        Raises RuntimeError before ``start()``.
        """
        ...

    def set_present_value_local(
        self,
        object_id: ObjectIdentifier,
        value: PropertyValue,
    ) -> Awaitable[None]:
        """Update Present_Value through the narrow, non-generic application Input authority.

        Accepted values are a finite REAL for Analog Input and for a Loop's
        control output, logical Enumerated 0/1 (INACTIVE/ACTIVE) for Binary Input,
        and Unsigned 1..=Number_Of_States for Multi-state Input. A noncommandable
        Analog, Binary or Multi-state Value takes the same datatype as its Input
        counterpart; a commandable one raises OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED
        (use ``write_property_local`` with a priority). Binary values are
        BACnet logical values after Polarity, not raw hardware/interface levels
        (a raw Binary Input state goes through ``set_physical_input_local``).
        While Out_Of_Service is set, Present_Value stays as it is to preserve
        network simulation ownership: an Input keeps the update, and its
        Present_Value becomes the latest one on the return to service; a
        Value or Loop raises WRITE_ACCESS_DENIED. A Life Safety Point or Zone
        takes an Enumerated BACnetLifeSafetyState (standard, or 256..=65535)
        whether or not Out_Of_Service is set, since clients never write its
        Present_Value; Tracking_Value, Silenced and Operation_Expected stay as
        they are. Other object types are not writable through this method.
        """
        ...

    def set_reliability_local(
        self,
        object_id: ObjectIdentifier,
        reliability: Reliability,
    ) -> Awaitable[None]:
        """Set the Reliability the application works out for an object, such as
        NO_SENSOR when its hardware reports a missing sensor.

        The built-in Inputs, Outputs and Values, the Integer Value, Loop,
        Schedule, Life Safety Point and Zone, Access Zone, Credential Data Input
        and Accumulator take it. Status_Flags' FAULT follows the change, and a
        COV subscriber is notified of it. The value stays until the application
        sets another: the object's own evaluation doesn't clear it. Like the
        other ``*_local`` inputs it is not audited.

        An object with Out_Of_Service set, whose Reliability a client may be
        simulating, raises WRITE_ACCESS_DENIED, and so does one whose
        Reliability_Evaluation_Inhibit is TRUE. A value outside
        BACnetReliability (11, 26 to 63, or past 65535) raises
        VALUE_OUT_OF_RANGE. An unknown object raises UNKNOWN_OBJECT and one that
        takes no Reliability OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED. Raises
        RuntimeError before ``start()``.
        """
        ...

    def set_physical_input_local(
        self,
        object_id: ObjectIdentifier,
        on: bool,
    ) -> Awaitable[None]:
        """Report the state the application read from a Binary Input's
        physical input, ``True`` for ON.

        In service Present_Value becomes that state through Polarity: ACTIVE
        for ON under NORMAL (0), INACTIVE for ON under REVERSE (1). A logical
        value goes through ``set_present_value_local`` instead. This route is
        taken while Out_Of_Service is set too: Present_Value then keeps a
        client's simulated value, and the return to service derives it from
        the latest input. Event and COV processing see the logical
        Present_Value. An unknown object raises UNKNOWN_OBJECT and any object
        other than a Binary Input OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED.
        Raises RuntimeError before ``start()``.
        """
        ...

    def set_polarity_local(
        self,
        object_id: ObjectIdentifier,
        polarity: Polarity | int,
    ) -> Awaitable[None]:
        """Set the Polarity of a Binary Input or Binary Output: a ``Polarity``
        or its number, NORMAL (0) or REVERSE (1). Clients can't write it.

        In service a Binary Input derives Present_Value again from the
        physical input it last took, and a Binary Output drives its physical
        output from its unchanged Present_Value with the new Polarity; out of
        service neither changes until the return to service. Any other int,
        negative included, raises VALUE_OUT_OF_RANGE before anything is
        awaited, an unknown object UNKNOWN_OBJECT and any other object
        OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED. Raises RuntimeError before
        ``start()``.
        """
        ...

    def physical_output_local(
        self,
        object_id: ObjectIdentifier,
    ) -> Awaitable[bool]:
        """The state to drive a Binary Output's physical output to, ``True``
        for ON.

        In service it is the commanded Present_Value through Polarity: ON for
        ACTIVE under NORMAL, OFF for ACTIVE under REVERSE. While
        Out_Of_Service is set it stays at the state it had when
        Out_Of_Service was set, though commands keep moving Present_Value. An
        unknown object raises UNKNOWN_OBJECT and any object other than a
        Binary Output OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED. Raises
        RuntimeError before ``start()``.
        """
        ...

    def report_access_event_local(
        self,
        object_id: ObjectIdentifier,
        event: int,
        tag: int,
        *,
        time: Optional[BACnetTimeStamp] = None,
        credential: Optional[
            ObjectIdentifier | tuple[ObjectIdentifier, ObjectIdentifier]
        ] = None,
        authentication_factor: Optional[tuple[int, int, bytes]] = None,
    ) -> Awaitable[None]:
        """Report an access event at an Access Point the server holds.

        Access_Event (``event``, a BACnetAccessEvent number),
        Access_Event_Tag (``tag``, the access transaction), Access_Event_Time
        (``time``, the Device clock's when omitted), Access_Event_Credential
        (``credential``, the no-credential reference when omitted) and
        Access_Event_Authentication_Factor (``authentication_factor`` as
        ``(format_type, format_class, value)``, the UNDEFINED factor when
        omitted) change together. A credential that isn't an Access
        Credential, a factor format outside the closed production, or an
        event that is neither a named BACnetAccessEvent nor a proprietary one
        from 512 to 65535, raises VALUE_OUT_OF_RANGE. While the point is out
        of service, or its Reliability isn't NO_FAULT_DETECTED, the event is
        refused with WRITE_ACCESS_DENIED and nothing changes. An unknown
        object raises UNKNOWN_OBJECT and any object other than an Access
        Point OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED. A new time sends the
        point's COV report, and a time the point stamps itself always moves,
        so events of one transaction each send one.
        """
        ...

    def report_credential_read_local(
        self,
        object_id: ObjectIdentifier,
        factor: tuple[int, int, bytes],
        *,
        update_time: Optional[BACnetTimeStamp] = None,
    ) -> Awaitable[None]:
        """Report a factor a Credential Data Input's reader has read.

        Present_Value takes ``factor``, ``(format_type, format_class,
        value)``, and Update_Time ``update_time``, the Device clock's when
        omitted, together. The factor must name one of the reader's
        ``supported_formats`` with its class, or be the UNDEFINED (0) or
        ERROR (1) factor with class 0, else VALUE_OUT_OF_RANGE. While the
        reader is out of service the read is kept aside, in place of the
        reader's earlier one: a client's simulated values stay served, no
        COV report goes out, and the return to service serves the latest
        read. An unknown object raises UNKNOWN_OBJECT and any object other
        than a Credential Data Input OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED. A
        new Update_Time sends the reader's COV report.
        """
        ...

    def report_door_state_local(
        self,
        object_id: ObjectIdentifier,
        *,
        door_status: Optional[int] = None,
        lock_status: Optional[int] = None,
        door_alarm_state: Optional[int] = None,
    ) -> Awaitable[None]:
        """Report an Access Door's hardware state.

        Whichever of Door_Status, Lock_Status and Door_Alarm_State is given,
        as BACnetDoorStatus, BACnetLockStatus and BACnetDoorAlarmState
        numbers, changes together; the others keep their values. A number
        outside its production, or an alarm state the door's Alarm_Values,
        Fault_Values and Masked_Alarm_Values don't admit, raises
        VALUE_OUT_OF_RANGE and nothing changes. While the door is out of
        service the values are kept aside, in place of the device's earlier
        ones: a client's simulated values stay served, no COV report or event
        follows, and the return to service serves the latest values
        reported. An unknown object raises UNKNOWN_OBJECT and any object
        other than an Access Door OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED. In
        service a new Door_Alarm_State sends the door's COV report, and the
        door's event algorithm sees it at once.
        """
        ...

    def set_tracking_value_local(
        self,
        object_id: ObjectIdentifier,
        value: PropertyValue,
    ) -> Awaitable[None]:
        """Set a Life Safety Point's or Zone's Tracking_Value, the live state the application derived.

        The value is an Enumerated BACnetLifeSafetyState, standard or from
        256..=65535: another number raises VALUE_OUT_OF_RANGE and another
        datatype INVALID_DATA_TYPE. An unknown object raises UNKNOWN_OBJECT and
        any object other than a Life Safety Point or Zone
        OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED. Present_Value, Silenced and
        Operation_Expected stay as they are, so an application that latches
        Present_Value until reset keeps reporting the live state here. While
        Out_Of_Service is set the value is held for the return to service and
        a client's simulated Tracking_Value stays in place. In service a
        SubscribeCOVProperty on Tracking_Value is notified of the change; a
        SubscribeCOV report doesn't carry it.
        """
        ...

    def set_program_state_local(
        self,
        object_id: ObjectIdentifier,
        value: PropertyValue,
    ) -> Awaitable[None]:
        """Report a Program's Program_State, the state of the process the application runs.

        Program_State is read-only on the network, and `write_property_local`
        refuses it with WRITE_ACCESS_DENIED too, so this is the application's
        route; a client asks for a change through Program_Change. The value
        is an Enumerated BACnetProgramState from 0 (IDLE) to 5 (UNLOADING): a
        larger number raises VALUE_OUT_OF_RANGE and another datatype
        INVALID_DATA_TYPE. An unknown object raises UNKNOWN_OBJECT and any
        object other than a Program OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED.
        """
        ...

    def set_load_control_shed_levels_local(
        self,
        object_id: ObjectIdentifier,
        shed_levels: Sequence[tuple[int, str]],
    ) -> Awaitable[None]:
        """Replace a running Load Control's Shed_Levels and Shed_Level_Descriptions (#2497).

        ``shed_levels`` is the ``add_load_control`` shape, ``(level,
        description)`` pairs in order of increasing shed, and may be a
        different number from before. A level of 0 raises
        BacnetProtocolError with VALUE_OUT_OF_RANGE and changes nothing; an
        unknown object raises UNKNOWN_OBJECT and any object other than a
        Load Control OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED. A request under
        way is put to ``shed`` again, and stays in its state unless the
        answer moves it; what that moves is reported through COV and saved
        with the request. Storage keeps only the elements a client wrote
        (#2502), not these levels: give them as ``add_load_control``
        keywords at every start, so a restored request is put to ``shed``
        with them. These replace the written elements, which win over the
        keywords' levels until then, and storage drops those in a save
        nobody waits for. If that save fails, the file holds the older state,
        written elements included, until a retry succeeds, and a restart
        before then serves them: the running server's next look tries again,
        and later tries back off to once every 64 s. Not audited, like
        ``set_reliability_local``.
        """
        ...

    def set_load_control_full_duty_baseline_local(
        self,
        object_id: ObjectIdentifier,
        kilowatts: Optional[float],
    ) -> Awaitable[None]:
        """Set a running Load Control's Full_Duty_Baseline in kilowatts, or clear it with None (#2497).

        A negative or non-finite value raises VALUE_OUT_OF_RANGE; the other
        errors are those of ``set_load_control_shed_levels_local``. A request
        under way is put to ``shed`` again with the new
        ``ShedRequest.full_duty_baseline``. Not audited.
        """
        ...

    def set_load_control_state_description_local(
        self,
        object_id: ObjectIdentifier,
        text: Optional[str],
    ) -> Awaitable[None]:
        """Set a running Load Control's State_Description, or clear it with None (#2497).

        The errors are those of ``set_load_control_shed_levels_local``. A
        SubscribeCOVProperty on State_Description hears of the change; the
        request is not looked at again. Clearing it sends a subscriber
        nothing, and the call is not audited.
        """
        ...

    def report_device_reset_local(self) -> Awaitable[None]:
        """Record a reset the application makes for its own reasons: a
        DEVICE_RESET Audit record from this device, with no invoke ID
        (#1564). A peer's accepted restart is recorded already. RuntimeError
        when the server is not running. On an endpoint's server (#2617) the
        record goes through the endpoint's ``source_audit_reporter``, as its
        peers' resets do, and nothing is recorded without one."""
        ...

    def purge_audit_log(self, object_id: ObjectIdentifier) -> Awaitable[None]:
        """Purge an Audit Log: clear its records and append a BUFFER_PURGED status record.

        No peer can purge an Audit Log, since its Record_Count is read-only,
        so this is the application's route. The record is appended whether or
        not logging is enabled, and also carries LOG_DISABLED while logging is
        off; Total_Record_Count keeps counting. The purge reaches storage
        before the log serves it. An unknown object
        raises UNKNOWN_OBJECT, any object other than an Audit Log
        OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED, and a missing clock or a failed
        commit DEVICE / OPERATIONAL_PROBLEM, leaving the log as it was. A
        server that is not running raises RuntimeError.
        """
        ...

    def set_controlled_variable_value_local(
        self,
        object_id: ObjectIdentifier,
        value: PropertyValue,
    ) -> Awaitable[None]:
        """Feed a Loop's measured Controlled_Variable_Value while the application runs its algorithm.

        The value must be a finite REAL: another datatype raises
        INVALID_DATA_TYPE and NaN or an infinity VALUE_OUT_OF_RANGE. An unknown
        object raises UNKNOWN_OBJECT and any object other than a Loop
        OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED. Unlike Present_Value, the update
        is accepted while Out_Of_Service is set. A SubscribeCOVProperty on the
        property is notified of the change; a SubscribeCOV on the Loop is not,
        and its next notification carries the new value. The property stays
        read-only over the network.
        """
        ...

    def add_averaging_sample_local(
        self,
        object_id: ObjectIdentifier,
        value: PropertyValue | None,
    ) -> Awaitable[None]:
        """Record one sample for an Averaging object, taken by the application.

        The server samples an object holding an Object_Property_Reference
        itself, every Window_Interval / Window_Samples seconds. For an object
        without one (its reference reads as the unset form, instance
        4194303), the application samples about that often and passes each
        result here; on one the server samples, a call is one more attempt and
        doesn't move the server's schedule. The value is a BOOLEAN (FALSE and
        TRUE count as 0 and 1), Signed, Unsigned, Enumerated or finite REAL;
        ``None`` records an attempt that produced no value, which counts
        toward Attempted_Samples but not Valid_Samples. Another datatype,
        Double included, raises INVALID_DATA_TYPE and NaN or an infinity
        VALUE_OUT_OF_RANGE, and a refused sample isn't counted. An unknown
        object raises UNKNOWN_OBJECT and any object other than an Averaging
        object OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED. Each call fills the next
        slot of the Window_Samples window, dropping the oldest once it is
        full, and Minimum_Value, Maximum_Value, Average_Value and the sample
        counts change together; with no valid sample in the window they read
        positive infinity, negative infinity and NaN. A SubscribeCOVProperty
        on one of them is notified when it changes (by the subscription's COV
        increment, if it gave one); SubscribeCOV on an Averaging object is
        refused.
        """
        ...

    def add_pulses_local(
        self,
        object_id: ObjectIdentifier,
        pulses: int,
    ) -> Awaitable[None]:
        """Feed an Accumulator the input pulses its meter produced since the
        last call, counted by the application.

        In service the pulses step Present_Value, through Prescale's ratio
        when the object has one, rolling over modulo Max_Pres_Value + 1. They
        also count toward Pulse_Rate: once Limit_Monitoring_Interval is set
        (``write_property_local`` or a client's write), the server closes a
        window at the end of each interval and Pulse_Rate becomes that
        window's count, which a SubscribeCOVProperty on it is notified of.
        While Out_Of_Service is set Present_Value holds and Pulse_Rate keeps
        a client's value: the pulses still fill the rate window, but
        Present_Value drops them rather than catching up later. Present_Value
        takes a write only then, an Unsigned up to Max_Pres_Value, and once
        back in service the pulses count on from the written value.
        Reliability takes a write only then too, to simulate a fault: one
        that isn't an Enumerated raises INVALID_DATA_TYPE, and the return to
        service puts back the Reliability held before.
        ``pulses`` is an unsigned 64-bit count; a negative or larger int
        raises OverflowError. An unknown object raises
        UNKNOWN_OBJECT and any object other than an Accumulator
        OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED.
        """
        ...

    def set_clock_zone(
        self, utc_offset_minutes: int, daylight_savings: bool
    ) -> Awaitable[None]:
        """Change the Device clock's zone while the server runs.

        ``utc_offset_minutes`` becomes the Device's UTC_Offset: minutes west
        of UTC, east negative, a multiple of 15 within -1440..=1440.
        ``daylight_savings`` becomes its Daylight_Savings_Status, which puts
        local time an hour ahead. A server starts in the zone its
        constructor's keywords of the same names give, and the change lasts
        until ``stop()``.

        The clock keeps its UTC instant, and one a TimeSynchronization set
        stays set, so Local_Date and Local_Time move by the difference
        between the zones. Schedules, calendars, Notification Class
        recipient windows and new timestamps follow at their next look at
        the clock; timestamps already recorded stay. A request sees the old
        pair or the new, never one of each. Both properties stay read-only
        to a peer unless the constructor's ``clock_zone_writable`` is True;
        a peer's write then moves the clock the same way. With
        ``device_storage_path`` too, this change, newer, drops a half a peer
        wrote from the file first; a save that fails raises and changes
        nothing.

        An offset outside that range or off the 15-minute grid raises
        ValueError when called, and an int past 16 bits OverflowError;
        nothing changes. The awaitable raises RuntimeError before start and
        after stop, and ValueError if the local date would leave 1900..=2154.
        """
        ...

    def comm_state(self) -> Awaitable[EnableDisable]:
        """Get the DeviceCommunicationControl state.

        Returns ``EnableDisable.ENABLE`` or ``EnableDisable.DISABLE_INITIATION``;
        the server refuses the deprecated ``DISABLE``, so it never reports it.
        Raises RuntimeError before start and after stop.
        """
        ...

    def cov_counters(self) -> Awaitable[CovCounters]:
        """Sample COV subscription and notification telemetry; zero at each start.

        Every field of the Rust CovCounters under the same name.
        subscriptions_active is a gauge; the rest are running totals.
        timed_changes_dropped counts timestamped COV-multiple changes lost for
        good, in whole or in part, the running signal for a subscriber whose
        maximum APDU can't hold one timestamped value.
        untimed_references_oversized counts each report that left out an
        untimestamped reference too large for one notification. Raises
        RuntimeError before start and after stop.
        """
        ...

    def event_notification_counters(self) -> Awaitable[EventNotificationCounters]:
        """Sample the totals of event notifications the server did not deliver.

        Every field of the Rust EventNotificationCounters under the same name,
        zero at each start. The recipient-list fields count transitions whose
        Notification Class lookup failed closed: the class is missing, its
        Recipient_List can't be read or decoded, or it serves more than 32
        destinations. An empty or fully filtered list, DCC and Event_Enable are
        not counted. The next three count matched destinations skipped while
        their route was resolved: a Device recipient with no current binding,
        a recipient that can't be routed as configured, and a confirmed
        recipient at a group address (a broadcast or a multicast one). The
        confirmed fields count
        notifications to one recipient that found no free invoke ID, were
        answered with an Error, Reject or Abort, or drew no acknowledgment
        after the last retry. unconfirmed_send_failed counts unconfirmed
        notifications the transport refused to send, once per destination.
        apdu_too_large counts notifications not sent to one destination
        because they exceed the local APDU size, received_not_forwarded
        counts received event notifications no Notification Forwarder took,
        and forwarding_cap_dropped counts destinations dropped because one
        notification already had 64 across the forwarders. Each destination's
        notifications wait in a lane of their own to go out in order:
        lane_full counts notifications dropped because their destination
        already had 64 waiting, lanes_entries_full those dropped with 1,024
        waiting in all, and lanes_full those dropped with 256 destinations
        waiting. cov_wait_expired counts changes whose COV notifications went
        out before their event notifications had, past the APDU timeout.
        Fields are sampled independently. Raises
        RuntimeError before start and after stop.
        """
        ...

    def forwarder_save_counters(self) -> Awaitable[dict[int, ForwarderSaveCounters]]:
        """Sample each Notification Forwarder's save counters, keyed by instance.

        The totals belong to the objects: they count from registration, and
        a forwarder without ``storage_path`` stays at zero. Raises
        RuntimeError before start and after stop.
        """
        ...

    def dcc_outcome_counters(self) -> Awaitable[DccOutcomeCounters]:
        """Sample completed admitted DCC handlers; zero on each new server lifetime.

        Accepted means state/timer commit, not response delivery. Independent
        samples are not an atomic aggregate. Excludes incomplete cancellation,
        duplicates, pre-handler rejection and timer expiry. No trace bridge or
        subscriber installation. ``throttled_total`` counts the requests
        ``password_throttle`` refused without comparing the password (#2915).
        Raises RuntimeError before start/after stop.
        """
        ...

    def reinit_outcome_counters(self) -> Awaitable[ReinitOutcomeCounters]:
        """Sample ReinitializeDevice password refusals; zero on each new server lifetime (#2915).

        ``password_failure_total`` counts wrong or missing passwords,
        ``throttled_total`` the requests ``password_throttle`` refused without
        comparing the password. A request that fails to decode is not
        counted. Independent samples are not an atomic aggregate. Raises
        RuntimeError before start/after stop.
        """
        ...

    def device_binding_conflicts(self) -> Awaitable[int]:
        """Count the server's Who-Is for a device that two or more stations answered.

        None of them was bound (#2825), and each is logged with the device
        and the stations: a first contact's Who-Is, a lapsed binding's, or
        the broadcast of a binding check's second read, when a station other
        than the one claiming the device answered it. The device is asked
        again later; a configured ``add_device_binding`` settles it. Zero at
        each start. Raises RuntimeError before start and after stop.
        """
        ...

    def sc_port_activation(self) -> Awaitable[ScPortActivationStatus]:
        """Whether changes to the server's BACnet/SC Network Port go into
        effect, and when they don't, why (#2852); and how many saves that
        were to put storage back after a refused activation failed
        (``storage_rollback_failures``). Read it after ``start()``: a server
        whose certificate storage refuses a save starts all the same, with
        the port read-only. RuntimeError before start and after stop."""
        ...

    def stage_sc_certificate(
        self,
        port: int,
        slot: Literal["operational", "issuer-1", "issuer-2"],
        pem: bytes | str,
    ) -> Awaitable[None]:
        """Stage ``pem`` in ``slot`` of the server's own BACnet/SC port
        ``port``, an instance (#2852). It replaces what the slot's File
        holds, as File_Size 0 and then the certificate would, and waits,
        Changes_Pending reading TRUE, until ``activate_sc_port`` or a peer's
        ReinitializeDevice puts it in force. ``pem`` is one PEM certificate;
        an empty one empties the slot. No ``sc_port_change_policy`` is
        asked: the application owns the device. The change is logged and
        audited as from the local device. A node's server
        (``BACnetNode.server``) has the same calls.

        A wrong type raises TypeError and a slot name ValueError, when the
        call is made. On await: ValueError for an instance with no BACnet/SC
        port; ``BacnetScPortRefusedError`` when the port takes no change
        (``reason``: ``"activation_off"``, ``"takes_no_changes"`` or
        ``"hub_lent"``); ``BacnetProtocolError`` for octets the TLS library
        doesn't read as one certificate (SECURITY / CERTIFICATE_MALFORMED)
        or too long for the File (OBJECT / FILE_FULL); ``BacnetStateError``
        before start, while the server stops and after."""
        ...

    def stage_sc_direct_connect(
        self,
        port: int,
        *,
        initiate: Optional[bool] = None,
        accept: Optional[bool] = None,
    ) -> Awaitable[None]:
        """Stage one of the BACnet/SC port ``port``'s direct-connect
        settings (#2852): ``initiate`` (SC_Direct_Connect_Initiate_Enable)
        or ``accept`` (SC_Direct_Connect_Accept_Enable), one per call. It
        waits as a staged certificate does. Neither or both raise ValueError
        when the call is made; a setting the link was not built for raises
        ``BacnetProtocolError`` (PROPERTY / WRITE_ACCESS_DENIED) on await,
        and the rest as ``stage_sc_certificate``."""
        ...

    def validate_sc_port(self, port: int) -> Awaitable[ScPortVerdict]:
        """Have the BACnet/SC port ``port``'s link judge what waits, changing
        nothing, as a peer's VALIDATE_CHANGES does, and return its verdict,
        which the port's Command_Validation_Result then reads (#2852). A
        write that lands after the copy the link judged makes it OBJECT /
        BUSY. On await, the refusals of ``stage_sc_certificate``."""
        ...

    def activate_sc_port(self, port: int) -> Awaitable[None]:
        """Put what waits on the BACnet/SC port ``port`` in force, as a
        peer's ReinitializeDevice ACTIVATE_CHANGES would, without its
        password, policy and ``on_reinitialize`` (#2852): the link prepares
        what waits, storage keeps it, and the link then connects again
        under it. A refusal leaves the changes waiting and the connections
        as they were, and saves storage back to what runs. When that save
        fails, storage keeps the refused set, which the next start would
        run: it is logged at warning and counted in ``sc_port_activation()``'s
        ``storage_rollback_failures``.

        On await: ``BacnetScPortRefusedError`` with ``reason``
        ``"nothing_waits"`` when nothing waits on the port;
        ``BacnetProtocolError`` for a set the link refuses (PROPERTY /
        INVALID_CONFIGURATION_DATA), a change that moved on since it was
        prepared, or storage's failure; and the other refusals of
        ``stage_sc_certificate``."""
        ...

    def sc_npdu_drop_counts(self) -> Awaitable[ScNpduDropCounts]:
        """Copy SC ingress counters; requires a started SC owner.

        Available while disconnected. Each call returns an independent dictionary;
        a new transport starts fresh counters. No network I/O is performed.
        """
        ...

    def sc_peer_info(self) -> Awaitable[ScPeerInfo | None]:
        """Observe the accepted active SC Hub without I/O, as
        ``BACnetClient.sc_peer_info()`` does (#2889); None while disconnected.
        RuntimeError for non-SC or stopped servers. Historical results own
        data only. Observation time is not certificate validation time.
        """
        ...

    def request_admission_counters(self) -> Awaitable[RequestAdmissionCounters]:
        """Sample counters; RuntimeError before start and after stop.

        Admitted totals count registered work, not successful response sends.
        """
        ...


# ---------------------------------------------------------------------------
# SC Hub
# ---------------------------------------------------------------------------

@type_check_only
class ScHubOutcomeCounts(TypedDict):
    """Per-start saturating outcomes; selected refusals are not delivered NAK counts."""
    uuid_replacements: int
    vmac_collision_rejections: int
    registered_capacity_rejections: int
    source_handshake_accept_drops: int
    """TCP accepts dropped because their source address already held
    ``max_handshakes_per_source`` unregistered connections while the hub
    held at least half of ``max_handshakes`` (#2914). Checked first, so
    these are not also counted in the two drops below."""
    total_active_accept_drops: int
    handshake_accept_drops: int
    tls_timeouts: int
    websocket_timeouts: int
    websocket_upgrade_refusals: int
    """WebSocket upgrades the hub refused (#2888): no BACnet/SC hub
    subprotocol offered, counted once the hub's 400 answer is written, or a
    request that is not a valid upgrade (method, HTTP version, a missing or
    malformed upgrade header or key, an unparseable request, or one too
    large or split across many small reads). Timeouts, a peer that resets
    before the 400 is written and a peer that ends the connection
    mid-request are not counted here."""
    connect_timeouts: int
    unicast_no_target: int
    unicast_target_limit: int
    unicast_send_timeout: int
    unicast_send_error: int
    heartbeat_retirements: int
    key_exchange_refusals: int
    """Handshakes refused because the client offered no group the hub's
    key-exchange policy allows (#2871)."""
    peer_chain_refusals: int
    """Handshakes refused because the client presented more certificates
    than the hub's ``peer_chain_limit`` (#2891), counted before any of
    them was checked."""
    authentication_refusals: int
    """Handshakes refused under the hub's ``authentication`` policy
    (#2872): a client whose certificates or handshake signature are not
    of a kind the policy verifies, or that offered no scheme it allows."""
    control_rate_drops: int
    """Network-layer messages over their client certificate's budget
    under the hub's ``control_rate_limit`` (#2034), dropped before relay,
    unicast or broadcast alike. APDUs are never charged."""

@type_check_only
class ScHubStatus(TypedDict):
    """Bounded hub snapshot: counts and kind labels only (no keys/VMAC maps)."""
    key_exchange_policy: ScKeyExchangePolicy
    key_exchange_policy_note: str | None
    key_exchange_fips_fallback: bool
    """True when the policy is ``"classical-only"`` because the TLS
    library's FIPS module cannot run ML-KEM on this CPU."""
    authentication_policy: ScAuthenticationPolicy
    """The hub's authentication policy (#2872)."""
    authentication_policy_note: str | None
    """Set for a policy other than the default: what it refuses."""
    hybrid_sessions: int
    classical_sessions: int
    listening: bool
    max_clients: int
    max_handshakes: int
    max_handshakes_per_source: int
    client_count: int
    handshake_count: int
    admin_denied: int
    broadcast_sender_exhausted: int
    broadcast_global_exhausted: int
    outcomes: ScHubOutcomeCounts

@final
class ScHubCertificateBinding:
    """Frozen installation group; exact leaf DER SHA-256, with redacted repr.

    Inputs are copied. UUID must be nonzero; VMAC and digest lists must be
    nonempty and distinct; reserved VMACs are invalid. Raises ValueError.
    """
    def __new__(
        cls, *, uuid: bytes, allowed_vmacs: Sequence[bytes], leaf_sha256: Sequence[bytes],
    ) -> ScHubCertificateBinding: ...
    @property
    def uuid(self) -> bytes: ...
    @property
    def allowed_vmacs(self) -> tuple[bytes, ...]: ...
    @property
    def leaf_sha256(self) -> tuple[bytes, ...]: ...

@final
class ScHub:
    """BACnet/SC Hub for relaying messages between SC nodes.

    Usage::

        hub = ScHub("0.0.0.0:47809", "cert.pem", "key.pem", b"\\x02\\x00\\x00\\x00\\x00\\x01",
                    ca_cert="ca.pem", device_uuid=provisioned_hub_uuid)
        await hub.start()
        print(await hub.url())
        print(await hub.status())
        print(await hub.shutdown_gracefully())  # "graceful" or "forced"

    The hub also works as an async context manager (starts on entry,
    forcefully stops on exit)::

        async with ScHub(..., device_uuid=provisioned_hub_uuid) as hub:
            ...

    ``ca_cert`` must name trusted issuer CA PEM certificates for mutual TLS.
    Omitted, None, or empty values raise ValueError at construction. The None
    default retains the existing positional layout only; there is no insecure
    mode. Invalid/unreadable credentials, or a file over 1 MiB, raise BacnetError
    from start(), before binding. Connections require TLS 1.3 and a valid trusted client certificate.

    ``device_uuid`` is required, keyword-only and copied from bytes/bytearray into
    owned storage. Missing/None, wrong length or all-zero UUID raises ValueError
    before file I/O. The caller provisions this hosting device identity before
    deployment and durably reuses the same bytes for its entire lifetime, including
    stop/start and fresh objects. No generation/storage or UUID-bit validation is
    provided. The hosting port's ``vmac`` must be six bytes (RuntimeError for wrong
    length), neither all zero nor all ff (ValueError). CA presence remains first,
    then VMAC validation, then UUID. No certificate-to-identity binding is implied.

    Admission and timeout policy is constructor-validated, before bind:
    ``max_clients``/``max_handshakes``/``max_handshakes_per_source`` caps
    (zero/overflowing raise ValueError, negative values raise OverflowError);
    ``max_handshakes_per_source`` (default 8) caps unregistered connections
    from one source address, checked first at accept but only while the hub
    holds at least half of ``max_handshakes`` of them, so a burst from one
    site reaches a quiet hub (#2914). A source is an IPv4 address, the /64
    of an off-link IPv6 address, or the whole address of a link-local peer
    or one in the hub's own /64; ``admission_policy`` is the static
    string ``"allow_all"`` (default), ``"deny_all"`` or
    ``"deny_uuid_replacement"`` (unknown strings raise
    ValueError, non-strings including callables raise TypeError — no Python
    callback can run under the native registry lock). Replacement refusal is a
    local security policy before protocol acceptance: it preserves an incumbent
    when the same claimed UUID requests its current or another VMAC. Default
    mode retains Annex AB replacement; a different-UUID VMAC collision keeps its
    standard NAK. UUID equality is not certificate identity proof. Graceful per-peer ack /
    close / overall millisecond bounds and handshake TLS / WebSocket-upgrade /
    Connect-Request millisecond bounds (out-of-range values raise ValueError).
    Optional Hub probes use ``probe_scan_interval_ms`` / ``probe_idle_age_ms`` /
    ``probe_ack_age_ms`` / ``probe_send_budget_ms`` (defaults 30000/60000/5000/5000).
    Strictly exceeded ages are checked at scans; ACK age starts at reservation,
    not completed send, and is not a hard closure deadline. Delayed ticks are
    skipped. Only matching valid ACKs refresh activity. Node keepalive is separate.
    A connector need not answer probes (#2141): an unanswered probe retires it
    only after ``probe_liveness_bound_ms`` (default 360000, at most 86400000)
    passes with nothing received from it since the probe, and is not repeated
    until it sends something. Its own Heartbeat-Request keeps it registered; a
    dead connector lingers that much longer.
    ``relay_send_budget_ms`` bounds each NPDU/opaque unicast, concurrent broadcast
    recipient and forwarded BVLC-Result acquisition+send attempt (default 5000),
    without timeout-driven retirement, retry or fabricated Result. Probe, control,
    cleanup and graceful shutdown stay separate. Unicast counters keep their scope.
    These values must be positive whole milliseconds <=2**63-1 and fit the native
    monotonic clock. Broadcast sender/global burst/per-second settings use native
    token buckets: bounds 1..=(2**64-1)//1_000_000_000, silent drops, existing counters.
    The sender budget is per client certificate (#2900): reconnects and parallel
    connections under one certificate share it, and so do clients that share one.
    All are constructor-validated before I/O. Negative/over-u64 integers raise
    OverflowError, nonintegers TypeError, other invalid bounds ValueError.
    ``certificate_bindings=None`` retains CA-valid admission. A nonempty group
    sequence enables mapped-only UUID/VMAC reservations, including offline nodes;
    existing admission_policy can further deny. Shared native validation rejects
    overlapping ownership and local Hub VMAC conflicts before PEM I/O/bind.
    Inputs are copied; status/repr/errors do not expose certificate contents.
    This is installation policy, not end-to-end relayed authentication.
    ``key_exchange`` (#2871) is the TLS key-exchange policy of every accepted
    connection, an ``ScKeyExchangePolicy`` name (ValueError otherwise);
    ``status()`` reports it with the sessions by kind and ``sessions()``
    lists what each client negotiated.
    ``authentication`` (#2872) is the TLS authentication policy of every
    accepted connection, an ``ScAuthenticationPolicy`` name (ValueError
    otherwise). ``"ml-dsa-required"`` needs
    ``key_exchange="hybrid-required"`` (ValueError otherwise) and ML-DSA-65
    or ML-DSA-87 files for ``ca_cert``, ``cert`` and ``key``, checked at
    ``start()``; a client of another kind is refused and counted in
    ``status()["outcomes"]["authentication_refusals"]``.
    ``peer_chain_limit`` (#2891, default 4, 1 to 16, ValueError outside
    that) is how many certificates a client may present, its own included:
    a longer chain is refused before any of it is checked and counted in
    ``status()["outcomes"]["peer_chain_refusals"]``. It counts
    certificates, not bytes.
    ``control_rate_limit`` (#2034, default None: the BACnet/SC transports'
    256 then 32 a second) is ``(burst, per_second)``, the network-layer
    messages each client certificate may have relayed back to back and then
    each second. The burst must be 1 to 4096 and the rate at least 1
    (ValueError otherwise; negative values raise OverflowError). A message
    over its certificate's budget is dropped before relay, unicast or
    broadcast, spends no broadcast budget, and counts in
    ``status()["outcomes"]["control_rate_drops"]``. APDUs are never
    charged. Reconnects and parallel connections under one certificate
    share its budget, and so do clients that share a certificate.
    ``stop()`` is forceful and idempotent; ``shutdown_gracefully()`` runs the
    Disconnect/Ack/close exchange and consumes the hub; dropping the hub
    without awaiting close only seals admission and cannot guarantee cleanup.
    """

    def __new__(
        cls,
        listen: str,
        cert: str,
        key: str,
        vmac: bytes,
        ca_cert: Optional[str] = None,
        *,
        device_uuid: Optional[Union[bytes, bytearray]] = None,
        max_clients: int = 256,
        max_handshakes: int = 256,
        max_handshakes_per_source: int = 8,
        admission_policy: Literal["allow_all", "deny_all", "deny_uuid_replacement"] = "allow_all",
        graceful_disconnect_ack_ms: int = 5000,
        graceful_ws_close_ms: int = 5000,
        graceful_overall_ms: int = 15000,
        handshake_tls_ms: int = 10000,
        handshake_websocket_upgrade_ms: int = 10000,
        handshake_connect_request_ms: int = 10000,
        probe_scan_interval_ms: int = 30000,
        probe_idle_age_ms: int = 60000,
        probe_ack_age_ms: int = 5000,
        probe_send_budget_ms: int = 5000,
        probe_liveness_bound_ms: int = 360000,
        broadcast_sender_burst: int = 1024,
        broadcast_sender_per_second: int = 128,
        broadcast_global_burst: int = 4096,
        broadcast_global_per_second: int = 512,
        control_rate_limit: tuple[int, int] | None = None,
        relay_send_budget_ms: int = 5000,
        certificate_bindings: Sequence[ScHubCertificateBinding] | None = None,
        key_exchange: ScKeyExchangePolicy = "prefer-hybrid",
        peer_chain_limit: int = 4,
        authentication: ScAuthenticationPolicy = "any-supported",
    ) -> ScHub: ...

    def start(self) -> Awaitable[None]:
        """Start the SC hub."""
        ...

    def stop(self) -> Awaitable[None]:
        """Stop the SC hub (forceful, idempotent)."""
        ...

    def shutdown_gracefully(self) -> Awaitable[Literal["graceful", "forced"]]:
        """Graceful shutdown; consumes the hub (RuntimeError if not started)."""
        ...

    def status(self) -> Awaitable[ScHubStatus]:
        """Bounded redacted snapshot (RuntimeError before start/after stop)."""
        ...

    def sessions(self) -> Awaitable[list[ScHubSession]]:
        """What each registered client's TLS handshake negotiated (#2871),
        ordered by VMAC: one entry per client, so at most ``max_clients``.
        RuntimeError before start and after stop."""
        ...

    def __aenter__(self) -> Awaitable[ScHub]: ...
    def __aexit__(
        self,
        _exc_type: Any = None,
        _exc_val: Any = None,
        _exc_tb: Any = None,
    ) -> Awaitable[None]: ...

    def address(self) -> Awaitable[Optional[str]]:
        """Get the address the hub is listening on (None before start)."""
        ...

    def url(self) -> Awaitable[Optional[str]]:
        """Get the WebSocket URL of the hub (None before start)."""
        ...


# ---------------------------------------------------------------------------
# Core types: a station behind a router (#2612)
# ---------------------------------------------------------------------------

@final
class RoutedTarget:
    """A station on another BACnet network (#2612), where ``BACnetClient``'s
    ``read_property``, ``read_property_multiple``, ``read_range``,
    ``read_log_page``, ``write_property``, ``atomic_read_file``,
    ``atomic_write_file``, ``subscribe_cov``, ``unsubscribe_cov``,
    ``subscribe_cov_property``, ``unsubscribe_cov_property`` and
    ``subscribe_cov_property_multiple`` take an ``address`` (#2617, #2613,
    #2588); the other typed calls take a local address only:
    ``RoutedTarget(network, address, router=None, *, one_station=False)``,
    in that order. A ``str`` address always names a station on the local link.

    ``network`` is the station's network number, an ``int`` from 1 to 65534
    (ValueError outside it, OverflowError outside 0 to 65535, TypeError for
    a ``bool``). ``address`` is the station's MAC on that network, 1 to 18
    octets: ``bytes`` as given, such as a ``DiscoveredDevice``'s
    ``source_address``, or a string in the binding's address forms:
    ``"ip:port"`` (a B/IP station's MAC is its IPv4 address and UDP port on
    any B/IP network, local or not), ``"bip6:N"`` or ``"bip6:0x..."`` (a
    B/IPv6 VMAC), two or more hex octets ``"aa:bb:..."``, or one octet in
    decimal as ``"N"`` or ``"mstp:N"`` (0 to 254), so
    ``RoutedTarget(5, "10") == RoutedTarget(5, b"\\x0a")``. The string forms
    refuse 255 (MS/TP's broadcast). A call raises BacnetError, before
    anything is sent or looked up, for an ``address`` that is a broadcast or
    a group on its network (#2709): ``b"\\xff"`` (MS/TP's broadcast), two
    octets beginning ``0x00`` or ``0xFF`` (a LonTalk broadcast or group),
    three octets of ``0xFF`` (no device's VMAC), or six beginning with four
    (the B/IP limited broadcast at any port, an Ethernet group, BACnet/SC's
    broadcast). ``one_station=True`` marks the address one station on its
    network (#2738), for the forms that are a station on some links: a call
    then goes to ``b"\\xff"`` (station 255 on ARCNET) and to two octets
    beginning ``0x00`` or ``0xFF`` (a gateway's virtual network numbering
    its stations in two octets), but not to ``b"\\x00\\x00"`` or
    ``b"\\xff\\xff"``; three and six octets are checked as unmarked. The
    mark only lifts, never refuses: ``b"\\x00"`` goes marked or not, so an
    ARCNET network's broadcast there is not caught.
    With no ``router``, a marked station at one of those forms is reached
    through its discovery-table row alone. A ``router`` that is a broadcast
    or group address on the local link raises BacnetError when a call is
    made, before anything is sent.

    ``router`` is the next hop's address on the local link, in the same
    forms or as ``bytes``, such as a routed ``DiscoveredDevice``'s
    ``mac_address``, or ``BACnetClient.discover_routers()``' ``mac``; each
    request goes through it. Without one, the client uses the route it
    knows: the router its discovery table names for the station, after
    one Who-Is addressed to that station when it has none, as
    ``BACnetClient.device()`` does, and with no answer one Who-Is to its
    network that only the station's own address answers (an MS/TP slave
    behind a slave proxy is found that way, and asked on its network first
    from then on). A station that answers neither raises
    ``BacnetLookupError``, and for 30 seconds a call to it with no router
    raises at once without asking again, unless an I-Am from it arrives
    first; calls made together for one station share one lookup. While the
    discovery table is full (4,096 addresses) it has no room for a new
    station's route. When it dropped an announcement during the lookup, the
    station's own or another's, the error names the table; passing ``router``
    works all the same (#3248). A Who-Is the link can't send raises the
    link's own error, and the next call asks again. To scan
    stations that never announce themselves, such as MS/TP slaves with no
    proxy, pass ``router`` from ``BACnetClient.discover_routers()``: without
    it each costs two 3-second Who-Is waits. A station on the client's own network,
    once it knows the number, is sent to directly either way. Other values raise ValueError, a type
    other than ``str`` or ``bytes`` TypeError, and so does a call in another
    order, since ``network`` takes an ``int``.

    Frozen; compares and hashes by its network, octets and one-station mark,
    however they were written; copies and pickles.
    """

    def __new__(
        cls,
        network: int,
        address: str | bytes,
        router: str | bytes | None = None,
        *,
        one_station: bool = False,
    ) -> RoutedTarget: ...
    @property
    def network(self) -> int: ...
    @property
    def address(self) -> bytes:
        """The station's MAC on its network."""
        ...
    @property
    def router(self) -> bytes | None:
        """The router's MAC on the local link, or None for the route the
        client knows."""
        ...
    @property
    def one_station(self) -> bool:
        """Whether the address is marked one station: ``b"\\xff"`` and two
        octets beginning ``0x00`` or ``0xFF`` (but ``b"\\x00\\x00"`` and
        ``b"\\xff\\xff"``) are a station."""
        ...


# ---------------------------------------------------------------------------
# Endpoint (RB-19): one transport above both roles
# ---------------------------------------------------------------------------

@type_check_only
class EndpointStatus(TypedDict):
    """Bounded endpoint snapshot: liveness, identity, transport, leases, policy counts.

    The ``*_full_drops`` keys count what a full queue had no room for, by
    class; a full queue never ends the node (#2635).
    ``unconfirmed_full_drops`` counts unconfirmed requests (I-Am, Who-Is,
    notifications) past their share of the request queue, which keeps a
    quarter for confirmed requests; ``confirmed_full_drops`` confirmed
    requests for the endpoint's own roles dropped unanswered, which their
    requesters send again (one the client's seat refuses counts in
    ``client_seat_full_drops``);
    ``answer_full_drops`` answers and segments (one no lease holds may not
    take the last quarter of the answer queue); ``policy_full_drops``
    refused APDUs (malformed, an unknown PDU type). Each queue of
    ``queue_capacity`` 2 or more keeps at least one slot in reserve; a
    capacity of 1 keeps none."""
    is_running: bool
    device_instance: int
    vendor_id: int
    max_apdu: int
    transport: str
    local_address: str
    active_leases: int
    ingress_policy: int
    no_server_role: int
    no_client_role: int
    unclaimed_terminal: int
    unconfirmed_full_drops: int
    confirmed_full_drops: int
    answer_full_drops: int
    policy_full_drops: int
    number_control_full_drops: int
    """Network-number controls (What-Is-Network-Number and
    Network-Number-Is) the full queue of the node's network-number owner
    had no room for (#2640), over the node's run."""
    client_seat_apdus: int
    """APDUs handed to the client on the link (#2617), over the node's run."""
    client_seat_full_drops: int
    """APDUs the client's queue refused, never waited for: those it had no room for, and those its tiers held back (copies of unconfirmed requests use at most half of it, confirmed requests to the client all but the quarter kept for its answers). On an endpoint with no server role, a confirmed request refused here is counted here, not in ``confirmed_full_drops``."""
    client_seat_control_full_drops: int
    """Network controls dropped the same way."""
    server_seat_apdus: int
    """APDUs handed to the endpoint's server (#2617), over the node's run."""
    server_seat_full_drops: int
    """APDUs the server's queue refused, never waited for, as the client's
    are counted: a confirmed request counted here went unanswered, and its
    requester's retry is its recovery."""
    server_seat_unclaimed_cov_notifications: int
    """Confirmed COV notifications of either form that came while no client
    was attached, which the server acknowledged in the client's place and
    dropped (#3029). One that doesn't decode draws the Reject a client
    gives it and isn't counted. A segmented one counts once, though each
    segment counts in ``server_seat_apdus``."""

@type_check_only
class ReadRangeResult(TypedDict):
    object_id: ObjectIdentifier
    property_id: PropertyIdentifier
    array_index: int | None
    result_flags: BitString
    item_count: int
    item_data: bytes
    first_sequence_number: int | None
    violations: list[str]

ReferenceTime = Union[
    datetime.datetime,
    tuple[tuple[int, int, int, int], tuple[int, int, int, int]],
]
"""A ByTime reference: a naive datetime in the device's local time, or a
``((year, month, day, day_of_week), (hour, minute, second, hundredths))``
pair."""

LogCursor = Union[
    None,
    Literal["oldest"],
    tuple[Literal["sequence"], int],
    tuple[Literal["position"], int],
    tuple[Literal["time"], ReferenceTime],
]
"""Where ``read_log_page`` starts; a list of the same two items works too."""

@type_check_only
class LogGap(TypedDict):
    """A page whose first record isn't the one asked for."""
    expected: int
    first: int
    skipped: int | None

@type_check_only
class LogPage(TypedDict):
    """One page of ``read_log_page``.

    ``records`` are dicts, oldest first, as ``decode_log_records`` returns
    them. ``next`` is never ``None`` or ``"oldest"``.
    """
    records: list[dict[str, Any]]
    first_sequence_number: int | None
    result_flags: BitString
    gap: LogGap | None
    violations: list[str]
    next: LogCursor
    done: bool
    wrapped: bool

@type_check_only
class ReadPropertyResult(TypedDict):
    property_id: PropertyIdentifier
    array_index: int | None
    value: PropertyValue | bytes | None
    error: tuple[ErrorClass, ErrorCode] | None

@type_check_only
class ReadAccessResult(TypedDict):
    object_id: ObjectIdentifier
    results: list[ReadPropertyResult]

@type_check_only
class NodeStatus(TypedDict):
    """``BACnetNode.status()`` (#2617): ``EndpointStatus``'s keys, with
    ``device_instance`` and ``vendor_id`` None on a silent node. The
    counters read as ``EndpointStatus`` describes them."""
    is_running: bool
    device_instance: int | None
    vendor_id: int | None
    max_apdu: int
    transport: str
    local_address: str
    active_leases: int
    ingress_policy: int
    no_server_role: int
    no_client_role: int
    unclaimed_terminal: int
    unconfirmed_full_drops: int
    confirmed_full_drops: int
    answer_full_drops: int
    policy_full_drops: int
    number_control_full_drops: int
    client_seat_apdus: int
    client_seat_full_drops: int
    client_seat_control_full_drops: int
    server_seat_apdus: int
    server_seat_full_drops: int
    server_seat_unclaimed_cov_notifications: int

@final
class BACnetNode:
    """One BACnet node on one link (#2617): a full client and, with a
    Device, a full server, on one address. Made by its link's constructor,
    ``BACnetNode.bip(...)``, ``BACnetNode.ipv6(...)``,
    ``BACnetNode.sc(...)``, ``BACnetNode.mstp(...)`` or, on a
    ``BACnetRouter``'s own application port, ``BACnetNode.router(...)``;
    ``BACnetNode(...)`` itself raises TypeError.

    Give exactly one of ``device_instance``, for a node with a Device, and
    ``silent=True``, for a node with none, which answers no Who-Is and
    serves nothing; neither or both is a ValueError.

    ``node.client`` is a ``BACnetClient`` and ``node.server`` a
    ``BACnetServer`` (None on a silent node), the same two objects for the
    node's life. Objects are added with ``node.server.add_*`` before
    ``start()``; once the node runs an ``add_*`` raises BacnetStateError.
    A client call before ``start()`` or after ``close()`` raises
    BacnetStateError, and so do the server's calls other than ``add_*``
    and its configuration. Their own ``start()``, ``stop()`` and the
    client's ``async with`` raise RuntimeError: the node starts and stops
    them.

    A start takes the objects added to ``node.server`` and builds the node
    from them; ``close()`` stops it. After ``close()`` the program adds its
    objects again before the next ``start()``: the run's objects, with
    what peers wrote to them, go with it. A start refused before the node
    runs gives the objects back. The server's configuration (its Audit
    recipient, Reporters and their settings, Audit Log parents, device
    bindings and Audit sink) persists across runs and may change between
    them; no call clears it. A start reads it when it takes the objects,
    after ``start()`` has returned its awaitable: a call before that
    applies to the run, and one after it raises RuntimeError. A restart
    needs each configured Reporter and the sink's Audit Log added again;
    otherwise the start raises ValueError ("no pending Audit Reporter
    object with instance N", "no pending Audit Log object with instance
    N"). An Audit Log added again under its instance keeps its parent and
    forwards to it.

    A start checks the configuration before it opens the link, so a fault
    there dials no hub and opens no serial port. It opens the link before it
    puts the objects in the node's database: on BACnet/SC it reads the TLS
    files and waits for the hub, on MS/TP it opens the serial port, on a
    router it takes the router's port. So a start that fails there, is
    cancelled there or meets a ``close()`` there gives the objects back. One
    cancelled after that finishes, then stops the run, and its objects are
    spent: add them again before the next start. A cancelled start raises
    CancelledError. A start that meets a ``close()`` while it checks or
    opens the link raises RuntimeError ("node startup cancelled by close");
    a ``close()`` that comes later lets the start return, then stops the
    run, whose objects are spent. An ``add_*`` of an object given back
    raises ValueError as a duplicate.

    What a cancelled start gives back returns a moment after the cancel, so
    an ``add_*`` or a ``start()`` straight after it can be refused as still
    in progress: ``await node.close()`` first, which waits for that start
    to end.

    When a start is refused once the node runs and its objects can't be
    given back, or the node doesn't stop, the error is a RuntimeError that
    says so, with the refusal as its ``__cause__``.

    Each constructor takes its link's keywords without a link prefix
    (``hub``, not ``sc_hub``), and a keyword of another link is a
    TypeError. The keywords every link shares:

    - The Device: ``device_name``, ``vendor_id``, ``device_uuid``,
      ``network_number`` and ``network_port_instance`` (the Network Port
      for the link), ``registered_network_port``, ``max_apdu``,
      ``segmentation_supported``, ``protocol_revision``,
      ``device_storage_path`` and the source Audit Reporter's
      ``source_audit_reporter``, ``audit_recipient`` and
      ``audit_device_bindings``, as the endpoint classes take them
      (``segmentation_supported`` was their ``segmentation``).
      ``max_apdu`` left out is the most the link carries: 1476, or 480 on
      MS/TP without ``extended_frames``. ``sc``, ``mstp`` and ``router``
      say which of the others differ there.
      ``audit_recipient`` is the Device's one Audit recipient: beside it
      ``node.server.configure_audit_recipient(...)`` and
      ``configure_audit_reporters(...)`` raise ValueError. Add the Reporter
      ``source_audit_reporter`` names with its settings,
      ``node.server.add_audit_reporter(1, "Source", audit_level=...,
      auditable_operations=...)``: without them that call raises ValueError,
      and without the Reporter the start does.
    - The requests, on either kind of node: ``apdu_timeout_ms``,
      ``apdu_retries``, ``apdu_segment_timeout_ms``,
      ``min_request_interval_ms``, ``queue_capacity`` and, on a silent
      node, ``max_apdu`` as the largest answer its client accepts.
    - The server: every non-link keyword of ``BACnetServer()``, with its
      name, default and refusals. ``rpm_max_result_elements`` is the
      endpoint classes' ``read_work_limit``.
    - The client: ``write_policy``, ``resolve_scope``,
      ``accept_complex_ack_for_simple_services`` and the ``watch_*``
      keywords, as ``BACnetClient()`` takes them.

    On a silent node a Device keyword or a server keyword raises ValueError,
    even at its default value: it would have nothing to act on. So that the
    node can tell, those with a default show it as ``...`` here; it is the
    default of the class the keyword comes from: ``device_name="BACnet
    Device"``, ``vendor_id=555``, ``network_number=0``,
    ``network_port_instance=1``, ``protocol_revision=22`` and
    ``segmentation_supported=Segmentation.SEGMENTED_BOTH``, as on the
    endpoint classes, and the server keywords' as on ``BACnetServer()``.

    The server's defaults are ``BACnetServer()``'s, not the endpoint
    classes': ``mutation_policy`` is ``"permissive"``, so peers may write,
    create and delete, and time synchronization is accepted.
    ``mutation_policy="read_only"`` denies writes, creates and deletes and
    leaves time synchronization to ``time_sync_policy``; with
    ``time_sync_policy={"enabled": False}`` it is the endpoint classes'
    stance. A ``reinit_password`` without ``on_reinitialize`` makes
    ``start()`` raise BacnetError.

    Usage::

        node = BACnetNode.bip(1001, interface="192.168.1.10")
        node.server.add_analog_input(1, "Zone Temp", present_value=21.5)
        async with node:
            value = await node.client.read_property(
                "192.168.1.20:47808", oid, PropertyIdentifier.PRESENT_VALUE)
    """

    def __new__(cls, *_args: Any, **_kwargs: Any) -> BACnetNode:
        """Raises TypeError naming the constructors."""
        ...
    @classmethod
    def bip(
        cls,
        device_instance: Optional[int] = None,
        *,
        interface: str = "0.0.0.0",
        port: int = 0xBAC0,
        broadcast_address: str = "255.255.255.255",
        share_port_by_address: bool = False,
        share_wildcard_port: bool = False,
        bbmd: Optional[Bbmd] = None,
        foreign_device: Optional[ForeignDevice] = None,
        multicast: Optional[Multicast] = None,
        silent: bool = False,
        device_name: str = ...,
        vendor_id: int = ...,
        device_uuid: Optional[bytes] = None,
        network_number: int = ...,
        network_port_instance: int = ...,
        registered_network_port: Optional[int] = None,
        max_apdu: Optional[int] = None,
        segmentation_supported: Segmentation = ...,
        apdu_timeout_ms: int = 6000,
        apdu_retries: int = 3,
        apdu_segment_timeout_ms: int = 5000,
        min_request_interval_ms: int = 0,
        queue_capacity: int = 256,
        protocol_revision: int = ...,
        device_storage_path: Optional[str] = None,
        source_audit_reporter: Optional[ObjectIdentifier] = None,
        audit_recipient: Optional[AuditRecipientInput] = None,
        audit_device_bindings: Optional[list[tuple[ObjectIdentifier, str | RoutedTarget]]] = None,
        mutation_policy: Literal["permissive", "deny_all", "read_only"] | MutationHandler = ...,
        dcc_password: Optional[str] = None,
        dcc_policy: str = ...,
        dcc_source_restriction: list[tuple[int | None, bytes]] | None = None,
        dcc_disable_rate_limit: tuple[int, int] | None = None,
        reinit_password: Optional[str] = None,
        password_throttle: PasswordThrottle | None = None,
        on_reinitialize: Optional[ReinitializeHandler] = None,
        after_reinitialize: Optional[AfterReinitialize] = None,
        max_confirmed_in_flight: int = ...,
        max_unconfirmed_in_flight: int = ...,
        max_confirmed_in_flight_per_peer: int = ...,
        max_unconfirmed_in_flight_per_peer: int = ...,
        confirmed_recovery_reserve: int = ...,
        max_recovery_in_flight_per_peer: int = ...,
        max_segmented_responses_per_peer: int = ...,
        rpm_max_result_elements: int = ...,
        rpm_max_service_ack_bytes: int = ...,
        alarm_summary_max_objects: int = ...,
        alarm_summary_max_service_ack_bytes: int = ...,
        enrollment_summary_max_objects: int = ...,
        enrollment_summary_max_service_ack_bytes: int = ...,
        atomic_read_file_max_requested_stream_octets: int = ...,
        atomic_read_file_max_requested_records: int = ...,
        atomic_read_file_max_service_ack_bytes: int = ...,
        atomic_write_file_max_stream_payload_octets: int = ...,
        atomic_write_file_max_records: int = ...,
        atomic_write_file_max_record_payload_bytes: int = ...,
        read_range_max_returned_items: int = ...,
        read_range_max_service_ack_bytes: int = ...,
        event_information_max_objects: int = ...,
        event_information_max_returned_summaries: int = ...,
        event_information_max_service_ack_bytes: int = ...,
        cov_policy: CovPolicy | None = None,
        time_sync_policy: TimeSyncPolicy | None = None,
        utc_offset_minutes: int = ...,
        daylight_savings: bool = ...,
        clock_zone_writable: bool = ...,
        write_policy: Optional[WritePolicy] = None,
        resolve_scope: Literal["local", "global"] | int | None = None,
        accept_complex_ack_for_simple_services: bool = False,
        watch_lifetime_ms: int = 300000,
        watch_poll_interval_ms: int = 10000,
        watch_subscribe: bool = True,
    ) -> BACnetNode:
        """A node on one B/IP UDP socket.

        ``interface`` is the announced IPv4 address or an interface name;
        ``port`` 0 asks for an ephemeral port, which ``local_address()``
        reports. ``share_port_by_address``, ``share_wildcard_port``,
        ``bbmd``, ``foreign_device`` and ``multicast`` read as
        ``BipEndpoint``'s keywords of the same names do."""
        ...
    @classmethod
    def ipv6(
        cls,
        device_instance: Optional[int] = None,
        *,
        interface: str,
        port: int = 0xBAC0,
        share_wildcard_port: bool = False,
        foreign_device: Optional[ForeignDevice] = None,
        silent: bool = False,
        device_name: str = ...,
        vendor_id: int = ...,
        device_uuid: Optional[bytes] = None,
        network_number: int = ...,
        network_port_instance: int = ...,
        registered_network_port: Optional[int] = None,
        max_apdu: Optional[int] = None,
        segmentation_supported: Segmentation = ...,
        apdu_timeout_ms: int = 6000,
        apdu_retries: int = 3,
        apdu_segment_timeout_ms: int = 5000,
        min_request_interval_ms: int = 0,
        queue_capacity: int = 256,
        protocol_revision: int = ...,
        device_storage_path: Optional[str] = None,
        source_audit_reporter: Optional[ObjectIdentifier] = None,
        audit_recipient: Optional[AuditRecipientInput] = None,
        audit_device_bindings: Optional[list[tuple[ObjectIdentifier, str | RoutedTarget]]] = None,
        mutation_policy: Literal["permissive", "deny_all", "read_only"] | MutationHandler = ...,
        dcc_password: Optional[str] = None,
        dcc_policy: str = ...,
        dcc_source_restriction: list[tuple[int | None, bytes]] | None = None,
        dcc_disable_rate_limit: tuple[int, int] | None = None,
        reinit_password: Optional[str] = None,
        password_throttle: PasswordThrottle | None = None,
        on_reinitialize: Optional[ReinitializeHandler] = None,
        after_reinitialize: Optional[AfterReinitialize] = None,
        max_confirmed_in_flight: int = ...,
        max_unconfirmed_in_flight: int = ...,
        max_confirmed_in_flight_per_peer: int = ...,
        max_unconfirmed_in_flight_per_peer: int = ...,
        confirmed_recovery_reserve: int = ...,
        max_recovery_in_flight_per_peer: int = ...,
        max_segmented_responses_per_peer: int = ...,
        rpm_max_result_elements: int = ...,
        rpm_max_service_ack_bytes: int = ...,
        alarm_summary_max_objects: int = ...,
        alarm_summary_max_service_ack_bytes: int = ...,
        enrollment_summary_max_objects: int = ...,
        enrollment_summary_max_service_ack_bytes: int = ...,
        atomic_read_file_max_requested_stream_octets: int = ...,
        atomic_read_file_max_requested_records: int = ...,
        atomic_read_file_max_service_ack_bytes: int = ...,
        atomic_write_file_max_stream_payload_octets: int = ...,
        atomic_write_file_max_records: int = ...,
        atomic_write_file_max_record_payload_bytes: int = ...,
        read_range_max_returned_items: int = ...,
        read_range_max_service_ack_bytes: int = ...,
        event_information_max_objects: int = ...,
        event_information_max_returned_summaries: int = ...,
        event_information_max_service_ack_bytes: int = ...,
        cov_policy: CovPolicy | None = None,
        time_sync_policy: TimeSyncPolicy | None = None,
        utc_offset_minutes: int = ...,
        daylight_savings: bool = ...,
        clock_zone_writable: bool = ...,
        write_policy: Optional[WritePolicy] = None,
        resolve_scope: Literal["local", "global"] | int | None = None,
        accept_complex_ack_for_simple_services: bool = False,
        watch_lifetime_ms: int = 300000,
        watch_poll_interval_ms: int = 10000,
        watch_subscribe: bool = True,
    ) -> BACnetNode:
        """A node on one B/IPv6 UDP socket on ``interface``, an IPv6
        address. A node with a Device takes the VMAC its device instance
        gives it (Clause H.7.2); a silent node a random one.
        ``share_wildcard_port`` and ``foreign_device`` read as
        ``BACnetClient(transport="ipv6")``'s keywords of the same names
        do."""
        ...
    @classmethod
    def sc(
        cls,
        device_instance: Optional[int] = None,
        *,
        hub: str,
        vmac: bytes,
        device_uuid: bytes,
        ca_cert: str,
        client_cert: str,
        client_key: str,
        heartbeat_interval_ms: int = 30000,
        heartbeat_timeout_ms: int = 60000,
        reconnect: Optional[ScReconnect] = None,
        failover_hub: str | None = None,
        connect_timeout_ms: int | None = None,
        key_exchange: ScKeyExchangePolicy = "prefer-hybrid",
        peer_chain_limit: int = 4,
        hub_name_check: ScHubNameCheck = "required",
        hub_key_pins: Sequence[str] | None = None,
        authentication: ScAuthenticationPolicy = "any-supported",
        npdu_per_origin_limit: int | None = None,
        control_rate_limit: tuple[int, int] | None = None,
        operational_certificate_file: int | None = None,
        issuer_certificate_files: tuple[int, int] | None = None,
        certificate_signing_request_file: int | None = None,
        port_change_policy: Literal["deny_all"] | ScPortChangeHandler | None = None,
        certificate_storage: Optional[str] = None,
        silent: bool = False,
        device_name: str = ...,
        vendor_id: int = ...,
        network_number: int = ...,
        network_port_instance: int = ...,
        registered_network_port: Optional[int] = None,
        max_apdu: Optional[int] = None,
        segmentation_supported: Segmentation = ...,
        apdu_timeout_ms: int = 6000,
        apdu_retries: int = 3,
        apdu_segment_timeout_ms: int = 5000,
        min_request_interval_ms: int = 0,
        queue_capacity: int = 256,
        protocol_revision: int = ...,
        device_storage_path: Optional[str] = None,
        source_audit_reporter: Optional[ObjectIdentifier] = None,
        audit_recipient: Optional[AuditRecipientInput] = None,
        audit_device_bindings: Optional[list[tuple[ObjectIdentifier, str | RoutedTarget]]] = None,
        mutation_policy: Literal["permissive", "deny_all", "read_only"] | MutationHandler = ...,
        dcc_password: Optional[str] = None,
        dcc_policy: str = ...,
        dcc_source_restriction: list[tuple[int | None, bytes]] | None = None,
        dcc_disable_rate_limit: tuple[int, int] | None = None,
        reinit_password: Optional[str] = None,
        password_throttle: PasswordThrottle | None = None,
        on_reinitialize: Optional[ReinitializeHandler] = None,
        after_reinitialize: Optional[AfterReinitialize] = None,
        max_confirmed_in_flight: int = ...,
        max_unconfirmed_in_flight: int = ...,
        max_confirmed_in_flight_per_peer: int = ...,
        max_unconfirmed_in_flight_per_peer: int = ...,
        confirmed_recovery_reserve: int = ...,
        max_recovery_in_flight_per_peer: int = ...,
        max_segmented_responses_per_peer: int = ...,
        rpm_max_result_elements: int = ...,
        rpm_max_service_ack_bytes: int = ...,
        alarm_summary_max_objects: int = ...,
        alarm_summary_max_service_ack_bytes: int = ...,
        enrollment_summary_max_objects: int = ...,
        enrollment_summary_max_service_ack_bytes: int = ...,
        atomic_read_file_max_requested_stream_octets: int = ...,
        atomic_read_file_max_requested_records: int = ...,
        atomic_read_file_max_service_ack_bytes: int = ...,
        atomic_write_file_max_stream_payload_octets: int = ...,
        atomic_write_file_max_records: int = ...,
        atomic_write_file_max_record_payload_bytes: int = ...,
        read_range_max_returned_items: int = ...,
        read_range_max_service_ack_bytes: int = ...,
        event_information_max_objects: int = ...,
        event_information_max_returned_summaries: int = ...,
        event_information_max_service_ack_bytes: int = ...,
        cov_policy: CovPolicy | None = None,
        time_sync_policy: TimeSyncPolicy | None = None,
        utc_offset_minutes: int = ...,
        daylight_savings: bool = ...,
        clock_zone_writable: bool = ...,
        write_policy: Optional[WritePolicy] = None,
        resolve_scope: Literal["local", "global"] | int | None = None,
        accept_complex_ack_for_simple_services: bool = False,
        watch_lifetime_ms: int = 300000,
        watch_poll_interval_ms: int = 10000,
        watch_subscribe: bool = True,
    ) -> BACnetNode:
        """A node on one BACnet/SC hub connection.

        ``hub`` is the hub's ``wss://`` URL and ``vmac`` this node's six-byte
        VMAC. ``device_uuid`` (16 bytes, not all zero) is the node's one
        lasting identity: the link sends it to the hub, also on a silent
        node, and a node with a Device has it as the Device's UUID.
        ``ca_cert``, ``client_cert`` and ``client_key`` are PEM file paths,
        read at each start, never here.

        The other link keywords read as ``BACnetClient``'s with ``sc_``
        before the name do: ``heartbeat_interval_ms``,
        ``heartbeat_timeout_ms``, ``failover_hub`` (needs ``reconnect``),
        ``connect_timeout_ms``, ``key_exchange``, ``peer_chain_limit``,
        ``hub_name_check``, ``hub_key_pins``, ``authentication``,
        ``npdu_per_origin_limit`` and ``control_rate_limit``; ``reconnect``
        has the same name there.

        ``operational_certificate_file``, ``issuer_certificate_files`` and
        ``certificate_signing_request_file`` name the File instances the
        Device's Network Port points at, as on ``ScEndpoint``. They describe
        the Device, so a silent node refuses them with ValueError.

        ``port_change_policy`` and ``certificate_storage`` (#2852) are
        ``BACnetServer``'s ``sc_port_change_policy`` and
        ``sc_certificate_storage``, for the Device's Network Port, which the
        node has without a call; a silent node refuses them too.

        ``protocol_revision=24`` lets peers change the port's certificates,
        so ``start()`` refuses it with BacnetError, before it dials the hub,
        without ``certificate_storage``, ``on_reinitialize``, ``reconnect`` or
        another of the pieces ``BACnetServer`` lists there.
        ``registered_network_port`` raises ValueError: only the B/IP and
        B/IPv6 constructors register one.

        The connection's events and state are ``node.client``'s:
        ``connection_events()``, whose first caller in a run starts at that
        run's first connect, and ``connection_status()``."""
        ...
    @classmethod
    def mstp(
        cls,
        device_instance: Optional[int] = None,
        *,
        serial_port: str,
        mac: int = 1,
        baud: int = 38400,
        max_master: int = 127,
        max_info_frames: int = 1,
        extended_frames: bool = False,
        echo: bool = False,
        echo_grace_ms: Optional[int] = None,
        transmit_latency_pad_ms: Optional[int] = None,
        usage_timeout_ms: Optional[int] = None,
        reply_timeout_ms: Optional[int] = None,
        silent: bool = False,
        device_name: str = ...,
        vendor_id: int = ...,
        device_uuid: Optional[bytes] = None,
        network_number: int = ...,
        network_port_instance: int = ...,
        registered_network_port: Optional[int] = None,
        max_apdu: Optional[int] = None,
        segmentation_supported: Segmentation = ...,
        apdu_timeout_ms: int = 6000,
        apdu_retries: int = 3,
        apdu_segment_timeout_ms: int = 5000,
        min_request_interval_ms: int = 0,
        queue_capacity: int = 256,
        protocol_revision: int = ...,
        device_storage_path: Optional[str] = None,
        source_audit_reporter: Optional[ObjectIdentifier] = None,
        audit_recipient: Optional[AuditRecipientInput] = None,
        audit_device_bindings: Optional[list[tuple[ObjectIdentifier, str | RoutedTarget]]] = None,
        mutation_policy: Literal["permissive", "deny_all", "read_only"] | MutationHandler = ...,
        dcc_password: Optional[str] = None,
        dcc_policy: str = ...,
        dcc_source_restriction: list[tuple[int | None, bytes]] | None = None,
        dcc_disable_rate_limit: tuple[int, int] | None = None,
        reinit_password: Optional[str] = None,
        password_throttle: PasswordThrottle | None = None,
        on_reinitialize: Optional[ReinitializeHandler] = None,
        after_reinitialize: Optional[AfterReinitialize] = None,
        max_confirmed_in_flight: int = ...,
        max_unconfirmed_in_flight: int = ...,
        max_confirmed_in_flight_per_peer: int = ...,
        max_unconfirmed_in_flight_per_peer: int = ...,
        confirmed_recovery_reserve: int = ...,
        max_recovery_in_flight_per_peer: int = ...,
        max_segmented_responses_per_peer: int = ...,
        rpm_max_result_elements: int = ...,
        rpm_max_service_ack_bytes: int = ...,
        alarm_summary_max_objects: int = ...,
        alarm_summary_max_service_ack_bytes: int = ...,
        enrollment_summary_max_objects: int = ...,
        enrollment_summary_max_service_ack_bytes: int = ...,
        atomic_read_file_max_requested_stream_octets: int = ...,
        atomic_read_file_max_requested_records: int = ...,
        atomic_read_file_max_service_ack_bytes: int = ...,
        atomic_write_file_max_stream_payload_octets: int = ...,
        atomic_write_file_max_records: int = ...,
        atomic_write_file_max_record_payload_bytes: int = ...,
        read_range_max_returned_items: int = ...,
        read_range_max_service_ack_bytes: int = ...,
        event_information_max_objects: int = ...,
        event_information_max_returned_summaries: int = ...,
        event_information_max_service_ack_bytes: int = ...,
        cov_policy: CovPolicy | None = None,
        time_sync_policy: TimeSyncPolicy | None = None,
        utc_offset_minutes: int = ...,
        daylight_savings: bool = ...,
        clock_zone_writable: bool = ...,
        write_policy: Optional[WritePolicy] = None,
        resolve_scope: Literal["local", "global"] | int | None = None,
        accept_complex_ack_for_simple_services: bool = False,
        watch_lifetime_ms: int = 300000,
        watch_poll_interval_ms: int = 10000,
        watch_subscribe: bool = True,
    ) -> BACnetNode:
        """A node on one MS/TP serial port, as one master station.

        ``serial_port`` is the device's path or name, opened at each start
        and never here: a port that doesn't open makes ``start()`` raise
        BacnetTransportError, with the objects still on ``node.server``.
        ``mac`` is this node's station.

        The other link keywords read as ``BACnetClient``'s with ``mstp_``
        before the name do: ``baud``, ``max_master``, ``max_info_frames``,
        ``extended_frames``, ``echo``, ``echo_grace_ms``,
        ``transmit_latency_pad_ms``, ``usage_timeout_ms`` and
        ``reply_timeout_ms``. A value out of range raises ValueError, as on
        ``MstpEndpoint``.

        ``max_apdu`` left out is 480, or 1476 with ``extended_frames=True``;
        a given value over that raises ValueError.

        The Device on MS/TP has no Network Port object, so
        ``network_number``, ``network_port_instance`` and
        ``registered_network_port`` raise ValueError, even at their
        defaults."""
        ...
    @classmethod
    def router(
        cls,
        router: BACnetRouter,
        device_instance: Optional[int] = None,
        *,
        silent: bool = False,
        device_name: str = ...,
        vendor_id: int = ...,
        device_uuid: Optional[bytes] = None,
        network_number: int = ...,
        network_port_instance: int = ...,
        registered_network_port: Optional[int] = None,
        max_apdu: Optional[int] = None,
        segmentation_supported: Segmentation = ...,
        apdu_timeout_ms: int = 6000,
        apdu_retries: int = 3,
        apdu_segment_timeout_ms: int = 5000,
        min_request_interval_ms: int = 0,
        queue_capacity: int = 256,
        protocol_revision: int = ...,
        device_storage_path: Optional[str] = None,
        source_audit_reporter: Optional[ObjectIdentifier] = None,
        audit_recipient: Optional[AuditRecipientInput] = None,
        audit_device_bindings: Optional[list[tuple[ObjectIdentifier, str | RoutedTarget]]] = None,
        mutation_policy: Literal["permissive", "deny_all", "read_only"] | MutationHandler = ...,
        dcc_password: Optional[str] = None,
        dcc_policy: str = ...,
        dcc_source_restriction: list[tuple[int | None, bytes]] | None = None,
        dcc_disable_rate_limit: tuple[int, int] | None = None,
        reinit_password: Optional[str] = None,
        password_throttle: PasswordThrottle | None = None,
        on_reinitialize: Optional[ReinitializeHandler] = None,
        after_reinitialize: Optional[AfterReinitialize] = None,
        max_confirmed_in_flight: int = ...,
        max_unconfirmed_in_flight: int = ...,
        max_confirmed_in_flight_per_peer: int = ...,
        max_unconfirmed_in_flight_per_peer: int = ...,
        confirmed_recovery_reserve: int = ...,
        max_recovery_in_flight_per_peer: int = ...,
        max_segmented_responses_per_peer: int = ...,
        rpm_max_result_elements: int = ...,
        rpm_max_service_ack_bytes: int = ...,
        alarm_summary_max_objects: int = ...,
        alarm_summary_max_service_ack_bytes: int = ...,
        enrollment_summary_max_objects: int = ...,
        enrollment_summary_max_service_ack_bytes: int = ...,
        atomic_read_file_max_requested_stream_octets: int = ...,
        atomic_read_file_max_requested_records: int = ...,
        atomic_read_file_max_service_ack_bytes: int = ...,
        atomic_write_file_max_stream_payload_octets: int = ...,
        atomic_write_file_max_records: int = ...,
        atomic_write_file_max_record_payload_bytes: int = ...,
        read_range_max_returned_items: int = ...,
        read_range_max_service_ack_bytes: int = ...,
        event_information_max_objects: int = ...,
        event_information_max_returned_summaries: int = ...,
        event_information_max_service_ack_bytes: int = ...,
        cov_policy: CovPolicy | None = None,
        time_sync_policy: TimeSyncPolicy | None = None,
        utc_offset_minutes: int = ...,
        daylight_savings: bool = ...,
        clock_zone_writable: bool = ...,
        write_policy: Optional[WritePolicy] = None,
        resolve_scope: Literal["local", "global"] | int | None = None,
        accept_complex_ack_for_simple_services: bool = False,
        watch_lifetime_ms: int = 300000,
        watch_poll_interval_ms: int = 10000,
        watch_subscribe: bool = True,
    ) -> BACnetNode:
        """A node on the application port of ``router``, a ``BACnetRouter``
        built with ``application=True`` (#3191); a router without it raises
        ValueError.

        The node is on each of the router's networks, at the router's own
        address there, and its Device is the router's. A local broadcast,
        such as its I-Am, goes to each of them, isolated ports included, and
        an answer goes back on the network its request came from. Name a
        peer by its network, as on ``BACnetClient(transport="router")``: a
        discovered device, ``"5:1234"`` or a ``RoutedTarget``. An ``ip:port``
        names no one of the networks, and a request to it raises
        BacnetError.

        Start the router first: ``start()`` takes its port, and raises
        BacnetStateError while the router doesn't run. A router makes one
        port per start. It is spent once a node or a client has taken it,
        also when that start then fails or the node closes: the next
        ``start()`` raises RuntimeError until the router is restarted, with
        ``close()`` and ``start()``. A start that fails so gives the objects
        back as on every link, and the same node starts with them after the
        router's restart. Closing the node leaves the router forwarding.
        Close the node before the router: once the router closes, each
        request fails with BacnetStateError (state ``"closed"``).

        A router has one Network Port per router port, so
        ``network_number``, ``network_port_instance`` and
        ``registered_network_port``, which describe a node's one Network
        Port, raise ValueError, even at their defaults. Add each to
        ``node.server`` before the start, with
        ``add_bip_network_port(..., network_number=...)``.

        ``audit_device_bindings`` takes a Device by its network and address,
        as a ``RoutedTarget`` or ``"5:0x0a000002bac0"``: a link address
        names no one station here, and raises ValueError, as an
        ``audit_recipient`` that is an address does.

        ``local_address()`` is the first router port's ``"ip:port"``; the
        others are in ``router.ports()``."""
        ...
    @property
    def client(self) -> BACnetClient:
        """The node's ``BACnetClient``, the same object for the node's
        life."""
        ...
    @property
    def server(self) -> BACnetServer | None:
        """The node's ``BACnetServer``, the same object for the node's
        life, or None on a silent node."""
        ...
    def start(self) -> Awaitable[None]:
        """Take the objects added to ``node.server``, build the node on its
        link and start both roles. A second start while it runs raises
        BacnetStateError. A link that doesn't open gives the objects back,
        and so does a start cancelled while it opens (see the class
        docs)."""
        ...
    def close(self) -> Awaitable[None]:
        """Stop both roles and release the link; safe before start and
        twice."""
        ...
    def __aenter__(self) -> Awaitable[BACnetNode]: ...
    def __aexit__(
        self,
        _exc_type: Any = None,
        _exc_val: Any = None,
        _exc_tb: Any = None,
    ) -> Awaitable[None]: ...
    def local_address(self) -> Awaitable[str]:
        """The node's address while it runs: ``"ip:port"`` on B/IP, the
        VMAC as ``"bip6:0x..."`` on B/IPv6, the VMAC the link connected with
        as ``"xx:xx:xx:xx:xx:xx"`` on BACnet/SC, the station in decimal on
        MS/TP, and the first router port's ``"ip:port"`` on a router.
        BacnetStateError before start and after close."""
        ...
    def status(self) -> Awaitable[NodeStatus]:
        """Bounded snapshot: liveness, identity, link, leases and counters.
        BacnetStateError before start and after close."""
        ...
    def broadcast_i_am(self) -> Awaitable[None]:
        """Broadcast one I-Am for the node's Device. BacnetStateError when
        the node isn't running; BacnetError on a silent node."""
        ...
    @property
    def device_instance(self) -> int | None:
        """The Device's instance, or None on a silent node."""
        ...
    @property
    def vendor_id(self) -> int | None:
        """The Device's vendor identifier, or None on a silent node."""
        ...
    @property
    def protocol_revision(self) -> int | None:
        """The Protocol_Revision the Device claims, or None on a silent
        node."""
        ...

@final
class BipEndpoint:
    """B/IP endpoint: one UDP socket that both initiates and executes.

    Two separately constructed objects (``BACnetClient`` + ``BACnetServer``)
    are two connections (two sockets/ports). The endpoint is the
    one-transport path: one socket serves both roles.

    Admission is lifecycle-lock acquisition, not Future creation. Explicit
    second start raises BacnetError; context reentry returns this endpoint.
    Close cancels pending connection preparation, then joins earlier admitted
    startup and teardown. A later start may restart without old registrations.
    Cancelled waiters do not abandon admitted node startup or cleanup;
    cancellation can race publication, so always await close for cleanup.
    Setup errors are delivered by awaiting start/context entry. BIPv6/Ethernet
    have no endpoint owner.

    The server role is a full ``BACnetServer`` (#2617), from
    ``await endpoint.server()``: it executes the services a standalone server
    does, answers Who-Is and Who-Has, and lists those services in the
    Device's Protocol_Services_Supported. Without ``mutation_policy`` it is
    read-only: a peer's write, create or delete is denied with SERVICES /
    SERVICE_REQUEST_DENIED, and reads, discovery, COV subscriptions and alarm
    acknowledgments are answered. Time synchronization is off on every
    endpoint until ``time_sync_policy`` turns it on, whatever the
    ``mutation_policy``: a default that differs from ``BACnetServer()``'s.

    ``segmentation`` (default ``Segmentation.SEGMENTED_BOTH``, #2617) is the
    Device's Segmentation_Supported, and both roles do what it says: the
    server reassembles segmented requests and sends long answers in segments,
    and ``client()`` takes segmented answers and sends a long request in
    segments, each only where the value allows it. A request that would
    need segments the endpoint doesn't send fails before anything goes out.
    ``Segmentation.NO_SEGMENTATION`` keeps every request and answer to one
    APDU, for a constrained link or a peer that can't segment.
    ``BACnetServer()`` has the same default. The keyword-only
    ``apdu_segment_timeout_ms`` (default 5000, positive when
    segmenting) is the Device's APDU_Segment_Timeout, which both roles use
    while they segment. ``client()`` reassembles a segmented COV
    notification while the Device takes segments (#2646).

    The keyword-only ``protocol_revision`` (default 22) is the
    Protocol_Revision the Device claims, 22, 23 or 24, as
    ``BACnetServer``'s is (#2846); any other value raises ValueError naming
    the three. The ``protocol_revision`` property reads it.

    ``device_instance`` takes 0 to 4194302. Instance 4194303 is reserved, as
    no object may have it, so it, or anything larger, raises ValueError at
    construction (#2171).

    For B/IP, ``interface`` accepts an IPv4 literal or the exact OS interface
    name (the adapter friendly name on Windows), resolved once, at
    construction, to one usable IPv4 address; ``broadcast_address`` is not
    derived from it. See "Selecting an interface" in docs/python-api.md.
    """

    # network_port_instance declares a snapshot; registered_network_port explicitly
    # selects it for one concrete-interface B/IP bind, in any one mode (normal,
    # foreign_device= or bbmd=). None stays unbound. Each mode answers/learns
    # local Network Number controls. Only explicit
    # registration supplies configured provenance; an unregistered owner starts unknown.

    def __new__(
        cls,
        device_instance: int,
        device_name: str = "BACnet Device",
        vendor_id: int = 555,
        interface: str = "0.0.0.0",
        port: int = 0xBAC0,
        broadcast_address: str = "255.255.255.255",
        network_number: int = 0,
        network_port_instance: int = 1,
        max_apdu: int = 1476,
        segmentation: Optional[Segmentation] = None,
        device_uuid: Optional[Union[bytes, bytearray]] = None,
        queue_capacity: int = 256,
        apdu_timeout_ms: int = 6000,
        apdu_retries: int = 3,
        registered_network_port: Optional[int] = None,
        *,
        apdu_segment_timeout_ms: int = 5000,
        protocol_revision: int = 22,
        read_work_limit: int = 256,
        share_port_by_address: bool = False,
        share_wildcard_port: bool = False,
        min_request_interval_ms: int = 0,
        bbmd: Optional[Bbmd] = None,
        foreign_device: Optional[ForeignDevice] = None,
        multicast: Optional[Multicast] = None,
        on_reinitialize: Optional[ReinitializeHandler] = None,
        after_reinitialize: Optional[AfterReinitialize] = None,
        reinit_password: Optional[str] = None,
        mutation_policy: Literal["permissive", "deny_all", "read_only"] | MutationHandler | None = None,
        cov_policy: CovPolicy | None = None,
        time_sync_policy: TimeSyncPolicy | None = None,
        device_storage_path: Optional[str] = None,
        source_audit_reporter: Optional[ObjectIdentifier] = None,
        audit_recipient: Optional[AuditRecipientInput] = None,
        audit_device_bindings: Optional[list[tuple[ObjectIdentifier, str | RoutedTarget]]] = None,
    ) -> BipEndpoint:
        """``mutation_policy`` (#2617): who may change the endpoint's
        objects, as ``BACnetServer``'s keyword of the same name takes it:
        ``"permissive"`` (any peer), ``"deny_all"`` (no peer, COV
        subscriptions included), ``"read_only"`` (the stance the endpoint
        takes without one) or a callable that gets a ``MutationContext``
        for each mutation and returns a bool, with that keyword's fail-closed
        rules. Without it (None, the default) the server is read-only: every
        write, create and delete is denied, and reads, discovery, COV
        subscriptions and alarm acknowledgments are answered. Given one, the
        server is the one ``BACnetServer`` with that policy is, but for time
        synchronization. ``cov_policy``: the server's ``CovPolicy``, read as
        ``BACnetServer``'s is. ``time_sync_policy``: None, the default, leaves
        TimeSynchronization and UTCTimeSynchronization off whatever the
        ``mutation_policy``, a default that differs from ``BACnetServer()``'s,
        which takes every valid request; a ``TimeSyncPolicy`` dict, read as
        ``BACnetServer``'s is, turns them on (``{}`` takes every valid
        request). The application changes its objects through
        ``await endpoint.server()``, whose COV and event notifications follow
        as on a standalone server, and records its own resets through that
        server's ``report_device_reset_local()``. ``ScEndpoint`` and
        ``MstpEndpoint`` take all three too.

        ``device_storage_path`` (#2730): the file in which the endpoint's
        Device keeps what peers write to it, as ``BACnetServer``'s keyword
        of the same name: with a ``mutation_policy`` that lets peers write,
        a written Description survives a restart. Without it, such a write
        lasts until ``close()``. A relative path is resolved here; an empty
        one raises BacnetError; a file that can't be read or loaded raises
        BacnetError at ``start()``, naming the path.
        ``ScEndpoint`` and ``MstpEndpoint`` take it too.

        ``source_audit_reporter`` / ``audit_recipient`` /
        ``audit_device_bindings`` (#2348): the Audit Reporter, added with
        ``add_audit_reporter``, through which the node reports the
        ReinitializeDevice resets, backups and restores the server carries
        out, its server's ``report_device_reset_local()`` calls and the reads
        and writes of its ``client()`` (#2617), each filtered by the
        Reporter's level and
        operations. It needs ``audit_recipient`` (the Device's Audit
        recipient) and a ``mutation_policy`` that decides writes, so that no
        peer redirects the audit trail unasked: none or ``"read_only"``,
        ``"deny_all"`` or a callable, never ``"permissive"`` (ValueError).
        The bindings are ``(Device identifier, "ipv4:port")``
        routes to recipient Devices, or ``"network:0xMAC[:one-station]"`` for one behind a
        router on that network (#2371; network 1 to 65534, MAC 1 to 18
        octets), or a ``RoutedTarget`` with no ``router`` for one there, the
        form that can mark the address ``one_station=True``, as the text
        ``"5:0xFF:one-station"`` does (#2738; the
        node learns the router, so one with a ``router`` raises
        ValueError). A confirmed Reporter has no route to a Device bound at a
        broadcast or group form on its network (``b"\\xff"``, two octets
        beginning ``0x00`` or ``0xFF``, and the rest ``RoutedTarget`` lists)
        and reads a configuration error; marked one station, it reaches
        those ``RoutedTarget`` lifts. A Reporter identifier of another type and
        the other shapes construction can check raise ValueError; a Reporter
        that wasn't added raises BacnetError at start. ``ScEndpoint`` and
        ``MstpEndpoint`` take them too, each binding address in its link's
        format (#2357) or the routed form.
        ``on_reinitialize`` / ``after_reinitialize``: execute
        ReinitializeDevice, as ``BACnetServer``'s keywords do (#1566);
        ``reinit_password`` (1 to 20 characters, else ValueError) is the
        password a request must carry; it needs ``on_reinitialize``, without
        which ``start()`` raises BacnetError naming both. Without ``on_reinitialize`` the server denies every
        ReinitializeDevice.
        ``bbmd`` / ``foreign_device`` (at most one, else ValueError): run
        the endpoint as a BBMD, or register it as a foreign device (#938).
        ``read_work_limit``: the server's ReadPropertyMultiple budget of
        result rows, ``BACnetServer``'s ``rpm_max_result_elements``: a
        ReadProperty counts its own row and a Group's member rows, a
        ReadPropertyMultiple every result, and one past it is aborted with
        OUT_OF_RESOURCES. Zero raises ValueError.
        ``share_port_by_address`` (default False): bind the interface address
        itself, so endpoints on other addresses of this host can share the
        port. Needs an explicit interface and a nonzero port; broadcasts and
        unicast are still handled in the order they arrived.
        ``share_wildcard_port`` (default False): share an explicitly
        requested port with other sockets on this host that bind it the
        same way. By default the endpoint claims its port, and ``start()``
        raises when another socket holds it; with sharing, each unicast
        reaches only one of the sockets on the port.
        ``min_request_interval_ms`` (default 0, no pacing; at most 3,600,000,
        else ValueError) paces the client role's confirmed requests to each
        destination exactly as ``BACnetClient``'s keyword does (#1542). A
        retry keeps its request's turn; replies, notifications and
        unconfirmed requests aren't paced.
        ``apdu_timeout_ms`` (default 6000) must be 1 to 4294967295, the
        range a Device can state, else ValueError."""
        ...

    def add_analog_input(self, instance: int, name: str, units: EngineeringUnits | int = 62, present_value: float | None = None, *, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, high_limit: float | None = None, low_limit: float | None = None, deadband: float | None = None, limit_enable: BitString | None = None, time_delay: int | None = None, time_delay_normal: int | None = None) -> None:
        """Register an Analog Input before start.

        ``present_value`` (a finite number) sets Present_Value directly, as
        a reading from the application; None gives none, and Present_Value
        starts at 0.0. NaN or an infinity raises BacnetProtocolError
        VALUE_OUT_OF_RANGE. Every point builder checks its registration as
        ``BACnetServer.add_analog_input`` says, with the same code (#2711).

        Profile keywords as on ``BACnetServer.add_analog_input``: each
        provisions its optional row, served only when given. The parameter
        keywords set those parameters as there, with the same checks."""
        ...
    def add_analog_output(self, instance: int, name: str, units: EngineeringUnits | int = 62, *, present_value: float | None = None, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, high_limit: float | None = None, low_limit: float | None = None, deadband: float | None = None, limit_enable: BitString | None = None, time_delay: int | None = None, time_delay_normal: int | None = None) -> None:
        """Register an Analog Output before start.

        ``present_value`` sets Relinquish_Default. The priority array starts
        empty, so Present_Value reads as that value until something is
        commanded. ``None`` keeps the object type's default."""
        ...

    def add_binary_output(self, instance: int, name: str, *, present_value: int | None = None, polarity: Polarity | int = 0, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, time_delay: int | None = None, time_delay_normal: int | None = None) -> None:
        """Register a Binary Output before start.

        ``present_value`` sets Relinquish_Default. The priority array starts
        empty, so Present_Value reads as that value until something is
        commanded. ``None`` keeps the object type's default."""
        ...

    def add_multistate_input(self, instance: int, name: str, number_of_states: int, *, present_value: int | None = None, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, alarm_values: list[int] | None = None, time_delay: int | None = None, time_delay_normal: int | None = None) -> None:
        """Register a Multi-state Input before start.

        ``present_value`` sets Present_Value directly. ``None`` keeps the
        object type's default. The three multi-state builders take 1 to
        1024 states; another count raises BacnetError."""
        ...

    def add_multistate_output(self, instance: int, name: str, number_of_states: int, *, present_value: int | None = None, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, time_delay: int | None = None, time_delay_normal: int | None = None) -> None:
        """Register a Multi-state Output before start.

        ``present_value`` sets Relinquish_Default. The priority array starts
        empty, so Present_Value reads as that value until something is
        commanded. ``None`` keeps the object type's default."""
        ...

    def add_multistate_value(self, instance: int, name: str, number_of_states: int, *, present_value: int | None = None, present_value_access: Literal["commandable", "writable", "read_only"] = "commandable", value_source_tracking: bool = False, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, alarm_values: list[int] | None = None, time_delay: int | None = None, time_delay_normal: int | None = None) -> None:
        """Register a Multi-state Value before start.

        ``present_value`` is the initial value. With
        ``present_value_access="commandable"`` (the default) it sets
        Relinquish_Default and the priority array starts empty, so
        Present_Value reads as that value until something is commanded; with
        "writable" or "read_only" it sets Present_Value directly. ``None``
        keeps the object type's default."""
        ...

    def add_analog_value(self, instance: int, name: str, units: EngineeringUnits | int = 62, *, present_value: float | None = None, present_value_access: Literal["commandable", "writable", "read_only"] = "commandable", value_source_tracking: bool = False, audit_level: Literal["default", "none", "audit_config", "audit_all"] | None = None, auditable_operations: int | None = None, audit_priority_filter: int | Literal["inherit"] | None = None, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, high_limit: float | None = None, low_limit: float | None = None, deadband: float | None = None, limit_enable: BitString | None = None, time_delay: int | None = None, time_delay_normal: int | None = None) -> None:
        """Optional AV Audit rows: None is absent; priority 'inherit' is present NULL.

        ``present_value`` is the initial value. With
        ``present_value_access="commandable"`` (the default) it sets
        Relinquish_Default and the priority array starts empty, so
        Present_Value reads as that value until something is commanded; with
        "writable" or "read_only" it sets Present_Value directly. ``None``
        keeps the object type's default.

        Access, Value_Source, profile and parameter keywords as on
        ``BACnetServer.add_analog_value``; tracking on a commandable object
        raises ValueError."""
        ...
    def add_binary_input(self, instance: int, name: str, *, present_value: int | None = None, polarity: Polarity | int = 0, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, alarm_value: int | None = None, time_delay: int | None = None, time_delay_normal: int | None = None) -> None:
        """Register a Binary Input before start.

        ``present_value`` is the logical value (already after Polarity): it
        sets Present_Value, and the object derives its physical input state
        from it. Left as ``None``, the object keeps its unset physical-input
        state.

        Profile keywords as on ``add_analog_input``, ``polarity``,
        ``alarm_value`` and the delays as on ``BACnetServer.add_binary_input``."""
        ...
    def add_binary_value(self, instance: int, name: str, *, present_value: int | None = None, present_value_access: Literal["commandable", "writable", "read_only"] = "commandable", value_source_tracking: bool = False, audit_level: Literal["default", "none", "audit_config", "audit_all"] | None = None, auditable_operations: int | None = None, audit_priority_filter: int | Literal["inherit"] | None = None, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, alarm_value: int | None = None, time_delay: int | None = None, time_delay_normal: int | None = None) -> None:
        """Optional BV Audit rows: None is absent; priority 'inherit' is present NULL.

        ``present_value`` is the initial value. With
        ``present_value_access="commandable"`` (the default) it sets
        Relinquish_Default and the priority array starts empty, so
        Present_Value reads as that value until something is commanded; with
        "writable" or "read_only" it sets Present_Value directly. ``None``
        keeps the object type's default.

        Access, Value_Source and profile keywords as on ``add_analog_value``,
        ``alarm_value`` and the delays as on ``BACnetServer.add_binary_value``."""
        ...
    def add_audit_reporter(self, instance: int, name: str, *, audit_level: Literal["none", "audit_config", "audit_all"], auditable_operations: int, issue_confirmed_notifications: bool = False) -> None:
        """Add an Audit Reporter for ``source_audit_reporter`` to select
        (#2348). ``audit_level`` and ``auditable_operations`` (bit n for
        AuditOperation n) are required, as on
        ``BACnetServer.configure_audit_reporters``, and filter what the
        node reports. Peers can't change them through an endpoint. A
        Reporter that ``source_audit_reporter`` doesn't select records
        nothing."""
        ...
    def add_group(
        self,
        instance: int,
        name: str,
        members: Optional[
            list[tuple[ObjectIdentifier, list[tuple[PropertyIdentifier, Optional[int]]]]]
        ] = None,
    ) -> None:
        """Group whose Present_Value is rebuilt from ``members`` on each read.

        ``members`` has the ``read_property_multiple`` spec shape. A member
        with no properties, or one reporting a group's Present_Value, raises
        ValueError naming its position and the rule. Any property identifier
        is taken, those ASHRAE assigns above 4194303 included. Indexes
        outside unsigned32 raise OverflowError.
        """
        ...

    def start(self) -> Awaitable[None]:
        """Admit one startup; second start while running raises BacnetError."""
        ...

    def close(self) -> Awaitable[None]:
        """Join earlier startup and cleanup; idempotent and safe after cancellation."""
        ...

    def __aenter__(self) -> Awaitable[BipEndpoint]: ...
    def __aexit__(
        self,
        _exc_type: Any = None,
        _exc_val: Any = None,
        _exc_tb: Any = None,
    ) -> Awaitable[None]: ...

    def client(self) -> Awaitable[BACnetClient]:
        """The ``BACnetClient`` on this endpoint's socket (#2617): the
        standalone class, with all its calls, on the endpoint's one address.
        While it runs, each call returns the same object; once its ``stop()``
        has finished, a fresh one. Its ``stop()`` and ``async with`` exit end
        the client role alone; the endpoint's close stops it too, and calls
        in flight end as a stopping client's do. RuntimeError before start,
        after close, and while the last client is still stopping or its stop
        failed (the error names the cause). On an endpoint built with
        ``source_audit_reporter``, the endpoint audits the client's reads
        and writes (#2617)."""
        ...

    def server(self) -> Awaitable[BACnetServer]:
        """The ``BACnetServer`` the endpoint's node runs on its socket
        (#2617): the standalone class, with its runtime calls, on the
        endpoint's one address and its objects. Each call returns a new
        handle on the one server. Its ``start()`` and ``stop()`` raise
        RuntimeError: the endpoint starts it, and the endpoint's
        ``close()`` stops it, after which its calls raise RuntimeError
        rather than wait. RuntimeError before start and after close."""
        ...

    def local_address(self) -> Awaitable[str]:
        """Active announced IP and actual UDP port; RuntimeError outside active state."""
        ...

    def status(self) -> Awaitable[EndpointStatus]:
        """Bounded snapshot (RuntimeError before start/after close)."""
        ...

    def foreign_registration(self) -> Awaitable[ForeignRegistrationStatus]:
        """How the foreign-device registration is going (#938), as for
        ``BACnetClient``. RuntimeError before start and after close."""
        ...

    def frames(self, capacity: int = 1024) -> Awaitable[FrameIterator]:
        """Observe the raw frames on the endpoint's own socket from now on,
        beside both roles' traffic, ``capacity`` frames queued at most (1 to
        65536, else ValueError). RuntimeError before start and after close.
        Close ends the iterator; a restart needs a new one."""
        ...

    def i_am_arrivals(self, capacity: int = 1024) -> Awaitable[IAmArrivalIterator]:
        """Follow every I-Am the endpoint's socket receives from now on, as
        ``BACnetClient.i_am_arrivals`` does (#2612). The endpoint's own I-Am
        come back to it, from its own address and naming its own device
        instance, is left out and counted in ``own_echoes``; another
        instance from that address is a record. RuntimeError before start
        and after close. Close ends the iterator."""
        ...

    def read_bdt(self, address: str) -> Awaitable[list[tuple[str, str]]]:
        """Read the Broadcast Distribution Table of the BBMD at ``address``
        (``"ip"`` or ``"ip:port"``) through this endpoint's own socket, beside
        the roles' traffic (#2612), as ``BACnetClient.read_bdt`` does: the
        same ``("ip:port", "mask")`` rows, and the same errors: a NAK raises
        BacnetBvlcNakError with its ``result_code`` (0x0020 from a node that
        is no BBMD), no answer within 3 seconds BacnetTimeoutError. A bad
        address raises ValueError before I/O; RuntimeError before start and
        after close, and for a read that ``close()`` cuts off (``close()``
        doesn't wait for one). A cancelled read gives its request up, so the
        same read can start again at once; the same read beside one still
        running is refused, as ``BACnetClient``'s is."""
        ...

    def read_fdt(self, address: str) -> Awaitable[list[FdtEntry]]:
        """Read the Foreign Device Table of the BBMD at ``address`` through
        this endpoint's own socket (#2612), as ``BACnetClient.read_fdt``
        does, with the errors of ``read_bdt``. The BVLC writes stay on
        ``BACnetClient``."""
        ...

    def broadcast_i_am(self) -> Awaitable[None]:
        """Broadcast one I-Am consistent with the composed identity."""
        ...

    @property
    def device_instance(self) -> int: ...
    @property
    def vendor_id(self) -> int: ...
    @property
    def protocol_revision(self) -> int:
        """The Protocol_Revision the Device claims: the constructor's
        ``protocol_revision`` (#2846)."""
        ...

@final
class ScEndpoint:
    """SC endpoint: one hub connection that both initiates and executes.

    ``sc_device_uuid`` is the single durable lifetime identity for both the
    hub dial and DEVICE_UUID. Lifecycle, ``segmentation`` (default
    ``SEGMENTED_BOTH``), ``apdu_segment_timeout_ms`` and
    ``protocol_revision`` mirror ``BipEndpoint``, but 24 raises ValueError:
    on BACnet/SC it needs storage for the device's certificates, which
    ``BACnetNode.sc`` takes (#2852).
    ``device_instance`` takes 0 to 4194302, as there: 4194303 or more raises
    ValueError at construction (#2171).
    """

    def __new__(
        cls,
        device_instance: int,
        sc_hub: str,
        sc_vmac: Union[bytes, bytearray],
        sc_ca_cert: str,
        sc_client_cert: str,
        sc_client_key: str,
        *,
        sc_device_uuid: Union[bytes, bytearray],
        device_name: str = "BACnet Device",
        vendor_id: int = 555,
        sc_heartbeat_interval_ms: int = 30000,
        sc_heartbeat_timeout_ms: int = 60000,
        network_number: int = 0,
        network_port_instance: int = 2,
        operational_certificate_file: int | None = None,
        issuer_certificate_files: tuple[int, int] | None = None,
        certificate_signing_request_file: int | None = None,
        max_apdu: int = 1476,
        segmentation: Optional[Segmentation] = None,
        apdu_segment_timeout_ms: int = 5000,
        protocol_revision: int = 22,
        queue_capacity: int = 256,
        read_work_limit: int = 256,
        min_request_interval_ms: int = 0,
        on_reinitialize: Optional[ReinitializeHandler] = None,
        after_reinitialize: Optional[AfterReinitialize] = None,
        reinit_password: Optional[str] = None,
        mutation_policy: Literal["permissive", "deny_all", "read_only"] | MutationHandler | None = None,
        cov_policy: CovPolicy | None = None,
        time_sync_policy: TimeSyncPolicy | None = None,
        device_storage_path: Optional[str] = None,
        source_audit_reporter: Optional[ObjectIdentifier] = None,
        audit_recipient: Optional[AuditRecipientInput] = None,
        audit_device_bindings: Optional[list[tuple[ObjectIdentifier, str | RoutedTarget]]] = None,
        reconnect: Optional[ScReconnect] = None,
        sc_failover_hub: str | None = None,
        sc_connect_timeout_ms: int | None = None,
        sc_key_exchange: ScKeyExchangePolicy = "prefer-hybrid",
        sc_peer_chain_limit: int = 4,
        sc_hub_name_check: ScHubNameCheck = "required",
        sc_hub_key_pins: Sequence[str] | None = None,
        sc_authentication: ScAuthenticationPolicy = "any-supported",
    ) -> ScEndpoint:
        """``read_work_limit``, ``min_request_interval_ms``,
        ``on_reinitialize``, ``after_reinitialize``, ``reinit_password``,
        ``mutation_policy``, ``cov_policy``, ``time_sync_policy`` and
        ``device_storage_path`` are as for ``BipEndpoint``.

        ``source_audit_reporter`` / ``audit_recipient`` /
        ``audit_device_bindings``: as on ``BipEndpoint`` (#2357), each
        binding address a VMAC as ``local_address()`` gives it
        (``"xx:xx:xx:xx:xx:xx"``) or as twelve hex digits, or a routed
        ``"network:0xMAC[:one-station]"`` or ``RoutedTarget``. An address
        ``audit_recipient`` takes another node's VMAC: never the broadcast
        or all-zero VMAC or this endpoint's own.

        ``reconnect``, ``sc_failover_hub`` and ``sc_connect_timeout_ms``: as
        on ``BACnetClient`` (#1946). ``reconnect`` (an ``ScReconnect``)
        redials a lost hub; ``sc_failover_hub`` (needs ``reconnect``, else
        ValueError) is a second hub's ``wss://`` URL, dialled with the same
        TLS settings when the primary can't be reached, and the endpoint
        keeps trying the primary and returns to it. ``sc_connect_timeout_ms``
        (at least 1, default 10000) bounds each hub dial and Connect-Request.
        Follow the link with ``connection_events()`` and
        ``connection_status()``.

        ``sc_key_exchange`` (#2871): the TLS key-exchange policy of every
        hub dial, an ``ScKeyExchangePolicy`` name; any other value raises
        ValueError.

        ``sc_peer_chain_limit`` (#2891): how many certificates the hub may
        present, its own included (default 4, 1 to 16; ValueError outside
        that, OverflowError when negative). A longer chain is refused
        before any of it is checked. It counts certificates, not bytes.

        ``sc_hub_name_check`` and ``sc_hub_key_pins`` (#2855): as on
        ``BACnetClient``, on dials to either hub URL.

        ``sc_authentication`` (#2872): the TLS authentication policy of
        every hub dial, an ``ScAuthenticationPolicy`` name; any other value
        raises ValueError, and so does ``"ml-dsa-required"`` without
        ``sc_key_exchange="hybrid-required"``.

        ``network_port_instance``'s BACnet/SC Network Port reports the
        VMAC the link connected with as its MAC_Address, which a hub's
        duplicate refusal can change (#2852).
        ``operational_certificate_file``, ``issuer_certificate_files`` and
        ``certificate_signing_request_file`` name the File instances its
        certificate rows point at: one, a pair and one, all four distinct
        and each left out keeping its default (4194299, (4194300, 4194301)
        and 4194302); a repeated or unaddressable instance raises
        ValueError. The Files themselves come with protocol revision 24."""
        ...

    def add_analog_input(self, instance: int, name: str, units: EngineeringUnits | int = 62, present_value: float | None = None, *, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, high_limit: float | None = None, low_limit: float | None = None, deadband: float | None = None, limit_enable: BitString | None = None, time_delay: int | None = None, time_delay_normal: int | None = None) -> None:
        """Register an Analog Input before start.

        ``present_value`` (a finite number) sets Present_Value directly, as
        a reading from the application; None gives none, and Present_Value
        starts at 0.0. NaN or an infinity raises BacnetProtocolError
        VALUE_OUT_OF_RANGE. Every point builder checks its registration as
        ``BACnetServer.add_analog_input`` says, with the same code (#2711).

        Profile keywords as on ``BACnetServer.add_analog_input``: each
        provisions its optional row, served only when given. The parameter
        keywords set those parameters as there, with the same checks."""
        ...
    def add_analog_output(self, instance: int, name: str, units: EngineeringUnits | int = 62, *, present_value: float | None = None, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, high_limit: float | None = None, low_limit: float | None = None, deadband: float | None = None, limit_enable: BitString | None = None, time_delay: int | None = None, time_delay_normal: int | None = None) -> None:
        """Register an Analog Output before start.

        ``present_value`` sets Relinquish_Default. The priority array starts
        empty, so Present_Value reads as that value until something is
        commanded. ``None`` keeps the object type's default."""
        ...

    def add_binary_output(self, instance: int, name: str, *, present_value: int | None = None, polarity: Polarity | int = 0, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, time_delay: int | None = None, time_delay_normal: int | None = None) -> None:
        """Register a Binary Output before start.

        ``present_value`` sets Relinquish_Default. The priority array starts
        empty, so Present_Value reads as that value until something is
        commanded. ``None`` keeps the object type's default."""
        ...

    def add_multistate_input(self, instance: int, name: str, number_of_states: int, *, present_value: int | None = None, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, alarm_values: list[int] | None = None, time_delay: int | None = None, time_delay_normal: int | None = None) -> None:
        """Register a Multi-state Input before start.

        ``present_value`` sets Present_Value directly. ``None`` keeps the
        object type's default. The three multi-state builders take 1 to
        1024 states; another count raises BacnetError."""
        ...

    def add_multistate_output(self, instance: int, name: str, number_of_states: int, *, present_value: int | None = None, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, time_delay: int | None = None, time_delay_normal: int | None = None) -> None:
        """Register a Multi-state Output before start.

        ``present_value`` sets Relinquish_Default. The priority array starts
        empty, so Present_Value reads as that value until something is
        commanded. ``None`` keeps the object type's default."""
        ...

    def add_multistate_value(self, instance: int, name: str, number_of_states: int, *, present_value: int | None = None, present_value_access: Literal["commandable", "writable", "read_only"] = "commandable", value_source_tracking: bool = False, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, alarm_values: list[int] | None = None, time_delay: int | None = None, time_delay_normal: int | None = None) -> None:
        """Register a Multi-state Value before start.

        ``present_value`` is the initial value. With
        ``present_value_access="commandable"`` (the default) it sets
        Relinquish_Default and the priority array starts empty, so
        Present_Value reads as that value until something is commanded; with
        "writable" or "read_only" it sets Present_Value directly. ``None``
        keeps the object type's default."""
        ...

    def add_analog_value(self, instance: int, name: str, units: EngineeringUnits | int = 62, *, present_value: float | None = None, present_value_access: Literal["commandable", "writable", "read_only"] = "commandable", value_source_tracking: bool = False, audit_level: Literal["default", "none", "audit_config", "audit_all"] | None = None, auditable_operations: int | None = None, audit_priority_filter: int | Literal["inherit"] | None = None, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, high_limit: float | None = None, low_limit: float | None = None, deadband: float | None = None, limit_enable: BitString | None = None, time_delay: int | None = None, time_delay_normal: int | None = None) -> None:
        """Optional AV Audit rows: None is absent; priority 'inherit' is present NULL.

        ``present_value`` is the initial value. With
        ``present_value_access="commandable"`` (the default) it sets
        Relinquish_Default and the priority array starts empty, so
        Present_Value reads as that value until something is commanded; with
        "writable" or "read_only" it sets Present_Value directly. ``None``
        keeps the object type's default.

        Access, Value_Source, profile and parameter keywords as on
        ``BACnetServer.add_analog_value``; tracking on a commandable object
        raises ValueError."""
        ...
    def add_binary_input(self, instance: int, name: str, *, present_value: int | None = None, polarity: Polarity | int = 0, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, alarm_value: int | None = None, time_delay: int | None = None, time_delay_normal: int | None = None) -> None:
        """Register a Binary Input before start.

        ``present_value`` is the logical value (already after Polarity): it
        sets Present_Value, and the object derives its physical input state
        from it. Left as ``None``, the object keeps its unset physical-input
        state.

        Profile keywords as on ``add_analog_input``, ``polarity``,
        ``alarm_value`` and the delays as on ``BACnetServer.add_binary_input``."""
        ...
    def add_binary_value(self, instance: int, name: str, *, present_value: int | None = None, present_value_access: Literal["commandable", "writable", "read_only"] = "commandable", value_source_tracking: bool = False, audit_level: Literal["default", "none", "audit_config", "audit_all"] | None = None, auditable_operations: int | None = None, audit_priority_filter: int | Literal["inherit"] | None = None, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, alarm_value: int | None = None, time_delay: int | None = None, time_delay_normal: int | None = None) -> None:
        """Optional BV Audit rows: None is absent; priority 'inherit' is present NULL.

        ``present_value`` is the initial value. With
        ``present_value_access="commandable"`` (the default) it sets
        Relinquish_Default and the priority array starts empty, so
        Present_Value reads as that value until something is commanded; with
        "writable" or "read_only" it sets Present_Value directly. ``None``
        keeps the object type's default.

        Access, Value_Source and profile keywords as on ``add_analog_value``,
        ``alarm_value`` and the delays as on ``BACnetServer.add_binary_value``."""
        ...
    def add_audit_reporter(self, instance: int, name: str, *, audit_level: Literal["none", "audit_config", "audit_all"], auditable_operations: int, issue_confirmed_notifications: bool = False) -> None:
        """Add an Audit Reporter for ``source_audit_reporter`` to select
        (#2348). ``audit_level`` and ``auditable_operations`` (bit n for
        AuditOperation n) are required, as on
        ``BACnetServer.configure_audit_reporters``, and filter what the
        node reports. Peers can't change them through an endpoint. A
        Reporter that ``source_audit_reporter`` doesn't select records
        nothing."""
        ...
    def add_group(
        self,
        instance: int,
        name: str,
        members: Optional[
            list[tuple[ObjectIdentifier, list[tuple[PropertyIdentifier, Optional[int]]]]]
        ] = None,
    ) -> None:
        """Group whose Present_Value is rebuilt from ``members`` on each read.

        ``members`` has the ``read_property_multiple`` spec shape. A member
        with no properties, or one reporting a group's Present_Value, raises
        ValueError naming its position and the rule. Any property identifier
        is taken, those ASHRAE assigns above 4194303 included. Indexes
        outside unsigned32 raise OverflowError.
        """
        ...

    def start(self) -> Awaitable[None]:
        """Admit one hub connection; second start while running raises BacnetError."""
        ...

    def close(self) -> Awaitable[None]:
        """Join earlier startup and cleanup; idempotent and safe after cancellation."""
        ...

    def __aenter__(self) -> Awaitable[ScEndpoint]: ...
    def __aexit__(
        self,
        _exc_type: Any = None,
        _exc_val: Any = None,
        _exc_tb: Any = None,
    ) -> Awaitable[None]: ...

    def client(self) -> Awaitable[BACnetClient]:
        """The ``BACnetClient`` on this endpoint's hub connection (#2617): the
        standalone class, with all its calls, on the endpoint's one address.
        While it runs, each call returns the same object; once its ``stop()``
        has finished, a fresh one. Its ``stop()`` and ``async with`` exit end
        the client role alone; the endpoint's close stops it too, and calls
        in flight end as a stopping client's do. RuntimeError before start,
        after close, and while the last client is still stopping or its stop
        failed (the error names the cause). On an endpoint built with
        ``source_audit_reporter``, the endpoint audits the client's reads
        and writes (#2617).

        It starts after the hub link is up, so its ``connection_events()``
        begins at that call, after the first ``connected``: read the link's
        state at once with its ``connection_status()``, or use this
        endpoint's ``connection_events()``, whose first call holds the
        events from the start."""
        ...

    def server(self) -> Awaitable[BACnetServer]:
        """The ``BACnetServer`` the endpoint's node runs on its hub
        connection (#2617), as ``BipEndpoint.server()`` gives one."""
        ...

    def local_address(self) -> Awaitable[str]:
        """VMAC hex for this SC node."""
        ...

    def status(self) -> Awaitable[EndpointStatus]:
        """Bounded snapshot (RuntimeError before start/after close)."""
        ...

    def broadcast_i_am(self) -> Awaitable[None]:
        """Broadcast one I-Am via the hub relay."""
        ...

    def connection_events(self) -> Awaitable[ScEventIterator]:
        """Subscribe to the SC hub-connector events (#1946), as
        ``BACnetClient.connection_events()`` does. The first call after a
        start gets the events since the node was built, starting with
        the first ``connected`` (#1908); a later call gets the events from
        that call on. A slow reader never holds up the connector: see
        ``ScEventIterator.missed``. Iteration ends when the endpoint closes.
        RuntimeError before start or after close."""
        ...

    def connection_status(self) -> Awaitable[ScLinkStatus]:
        """Snapshot the SC hub link without I/O (#1946), as
        ``BACnetClient.connection_status()`` does. RuntimeError before start
        or after close."""
        ...

    def sc_peer_info(self) -> Awaitable[ScPeerInfo | None]:
        """Observe the accepted active SC Hub without I/O, as
        ``BACnetClient.sc_peer_info()`` does (#2889); None while the hub link
        is down. RuntimeError before start or after close. Historical results
        own data only. Observation time is not certificate validation time.
        """
        ...

    @property
    def device_instance(self) -> int: ...
    @property
    def vendor_id(self) -> int: ...
    @property
    def protocol_revision(self) -> int:
        """The Protocol_Revision the Device claims: the constructor's
        ``protocol_revision`` (#2846)."""
        ...

@final
class MstpEndpoint:
    """MS/TP endpoint: one serial owner that both initiates and executes.

    Opens a real serial device via ``TokioSerialPort`` like the current
    wrappers. Lifecycle, ``segmentation`` (default ``SEGMENTED_BOTH``),
    ``apdu_segment_timeout_ms`` and ``protocol_revision`` mirror
    ``BipEndpoint``.
    ``device_instance`` takes 0 to 4194302, as there: 4194303 or more raises
    ValueError at construction (#2171).
    """

    def __new__(
        cls,
        device_instance: int,
        serial_port: str,
        device_name: str = "BACnet Device",
        vendor_id: int = 555,
        mstp_baud: int = 38400,
        mstp_mac: int = 1,
        mstp_max_master: int = 127,
        mstp_max_info_frames: int = 1,
        max_apdu: int = 480,
        segmentation: Optional[Segmentation] = None,
        device_uuid: Optional[Union[bytes, bytearray]] = None,
        queue_capacity: int = 256,
        apdu_timeout_ms: int = 6000,
        apdu_retries: int = 3,
        *,
        apdu_segment_timeout_ms: int = 5000,
        protocol_revision: int = 22,
        read_work_limit: int = 256,
        min_request_interval_ms: int = 0,
        mstp_extended_frames: bool = False,
        mstp_echo: bool = False,
        mstp_echo_grace_ms: Optional[int] = None,
        mstp_transmit_latency_pad_ms: Optional[int] = None,
        mstp_usage_timeout_ms: Optional[int] = None,
        mstp_reply_timeout_ms: Optional[int] = None,
        on_reinitialize: Optional[ReinitializeHandler] = None,
        after_reinitialize: Optional[AfterReinitialize] = None,
        reinit_password: Optional[str] = None,
        mutation_policy: Literal["permissive", "deny_all", "read_only"] | MutationHandler | None = None,
        cov_policy: CovPolicy | None = None,
        time_sync_policy: TimeSyncPolicy | None = None,
        device_storage_path: Optional[str] = None,
        source_audit_reporter: Optional[ObjectIdentifier] = None,
        audit_recipient: Optional[AuditRecipientInput] = None,
        audit_device_bindings: Optional[list[tuple[ObjectIdentifier, str | RoutedTarget]]] = None,
    ) -> MstpEndpoint:
        """``read_work_limit``, ``min_request_interval_ms``,
        ``on_reinitialize``, ``after_reinitialize``, ``reinit_password``,
        ``mutation_policy``, ``cov_policy``, ``time_sync_policy`` and
        ``device_storage_path`` are as for ``BipEndpoint``, and so is the
        range of ``apdu_timeout_ms``. Here
        ``after_reinitialize`` runs once the SimpleACK is queued, before the
        token sends it: stopping the endpoint at once can drop the reply, so
        wait a short while first.

        ``max_apdu`` must fit the link: 480 by default, or 1476 with
        ``mstp_extended_frames=True``, which turns on extended frames (Types
        32 and 33, NPDUs of up to 1497 octets) as for ``BACnetClient``.
        Every node on the link must then take extended frames; each port's
        transmit queues reserve 768 KiB instead of 272 KiB.

        ``mstp_echo=True`` declares an adapter that returns every octet the
        station sends, and ``mstp_echo_grace_ms`` how long after a frame its
        echo may still arrive (None: 40 ms), as for ``BACnetClient``. A grace
        of 0, or one given without ``mstp_echo=True``, raises ValueError here;
        a negative grace, or one above 4294967295, raises OverflowError.

        ``mstp_transmit_latency_pad_ms``, ``mstp_usage_timeout_ms`` and
        ``mstp_reply_timeout_ms`` are as for ``BACnetClient``, but a value
        out of range raises ValueError here.

        ``source_audit_reporter`` / ``audit_recipient`` /
        ``audit_device_bindings``: as on ``BipEndpoint`` (#2357), each
        binding address a station in decimal digits, as ``local_address()``
        gives it (``"2"``), or a routed ``"network:0xMAC[:one-station]"`` or
        ``RoutedTarget``. An address
        ``audit_recipient`` takes another station: never 255 or this
        endpoint's own."""
        ...

    def add_analog_input(self, instance: int, name: str, units: EngineeringUnits | int = 62, present_value: float | None = None, *, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, high_limit: float | None = None, low_limit: float | None = None, deadband: float | None = None, limit_enable: BitString | None = None, time_delay: int | None = None, time_delay_normal: int | None = None) -> None:
        """Register an Analog Input before start.

        ``present_value`` (a finite number) sets Present_Value directly, as
        a reading from the application; None gives none, and Present_Value
        starts at 0.0. NaN or an infinity raises BacnetProtocolError
        VALUE_OUT_OF_RANGE. Every point builder checks its registration as
        ``BACnetServer.add_analog_input`` says, with the same code (#2711).

        Profile keywords as on ``BACnetServer.add_analog_input``: each
        provisions its optional row, served only when given. The parameter
        keywords set those parameters as there, with the same checks."""
        ...
    def add_analog_output(self, instance: int, name: str, units: EngineeringUnits | int = 62, *, present_value: float | None = None, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, high_limit: float | None = None, low_limit: float | None = None, deadband: float | None = None, limit_enable: BitString | None = None, time_delay: int | None = None, time_delay_normal: int | None = None) -> None:
        """Register an Analog Output before start.

        ``present_value`` sets Relinquish_Default. The priority array starts
        empty, so Present_Value reads as that value until something is
        commanded. ``None`` keeps the object type's default."""
        ...

    def add_binary_output(self, instance: int, name: str, *, present_value: int | None = None, polarity: Polarity | int = 0, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, time_delay: int | None = None, time_delay_normal: int | None = None) -> None:
        """Register a Binary Output before start.

        ``present_value`` sets Relinquish_Default. The priority array starts
        empty, so Present_Value reads as that value until something is
        commanded. ``None`` keeps the object type's default."""
        ...

    def add_multistate_input(self, instance: int, name: str, number_of_states: int, *, present_value: int | None = None, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, alarm_values: list[int] | None = None, time_delay: int | None = None, time_delay_normal: int | None = None) -> None:
        """Register a Multi-state Input before start.

        ``present_value`` sets Present_Value directly. ``None`` keeps the
        object type's default. The three multi-state builders take 1 to
        1024 states; another count raises BacnetError."""
        ...

    def add_multistate_output(self, instance: int, name: str, number_of_states: int, *, present_value: int | None = None, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, time_delay: int | None = None, time_delay_normal: int | None = None) -> None:
        """Register a Multi-state Output before start.

        ``present_value`` sets Relinquish_Default. The priority array starts
        empty, so Present_Value reads as that value until something is
        commanded. ``None`` keeps the object type's default."""
        ...

    def add_multistate_value(self, instance: int, name: str, number_of_states: int, *, present_value: int | None = None, present_value_access: Literal["commandable", "writable", "read_only"] = "commandable", value_source_tracking: bool = False, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, alarm_values: list[int] | None = None, time_delay: int | None = None, time_delay_normal: int | None = None) -> None:
        """Register a Multi-state Value before start.

        ``present_value`` is the initial value. With
        ``present_value_access="commandable"`` (the default) it sets
        Relinquish_Default and the priority array starts empty, so
        Present_Value reads as that value until something is commanded; with
        "writable" or "read_only" it sets Present_Value directly. ``None``
        keeps the object type's default."""
        ...

    def add_analog_value(self, instance: int, name: str, units: EngineeringUnits | int = 62, *, present_value: float | None = None, present_value_access: Literal["commandable", "writable", "read_only"] = "commandable", value_source_tracking: bool = False, audit_level: Literal["default", "none", "audit_config", "audit_all"] | None = None, auditable_operations: int | None = None, audit_priority_filter: int | Literal["inherit"] | None = None, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, high_limit: float | None = None, low_limit: float | None = None, deadband: float | None = None, limit_enable: BitString | None = None, time_delay: int | None = None, time_delay_normal: int | None = None) -> None:
        """Optional AV Audit rows: None is absent; priority 'inherit' is present NULL.

        ``present_value`` is the initial value. With
        ``present_value_access="commandable"`` (the default) it sets
        Relinquish_Default and the priority array starts empty, so
        Present_Value reads as that value until something is commanded; with
        "writable" or "read_only" it sets Present_Value directly. ``None``
        keeps the object type's default.

        Access, Value_Source, profile and parameter keywords as on
        ``BACnetServer.add_analog_value``; tracking on a commandable object
        raises ValueError."""
        ...
    def add_binary_input(self, instance: int, name: str, *, present_value: int | None = None, polarity: Polarity | int = 0, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, alarm_value: int | None = None, time_delay: int | None = None, time_delay_normal: int | None = None) -> None:
        """Register a Binary Input before start.

        ``present_value`` is the logical value (already after Polarity): it
        sets Present_Value, and the object derives its physical input state
        from it. Left as ``None``, the object keeps its unset physical-input
        state.

        Profile keywords as on ``add_analog_input``, ``polarity``,
        ``alarm_value`` and the delays as on ``BACnetServer.add_binary_input``."""
        ...
    def add_binary_value(self, instance: int, name: str, *, present_value: int | None = None, present_value_access: Literal["commandable", "writable", "read_only"] = "commandable", value_source_tracking: bool = False, audit_level: Literal["default", "none", "audit_config", "audit_all"] | None = None, auditable_operations: int | None = None, audit_priority_filter: int | Literal["inherit"] | None = None, tags: Optional[list[NameValue]] = None, profile_location: Optional[str] = None, profile_name: Optional[str] = None, alarm_value: int | None = None, time_delay: int | None = None, time_delay_normal: int | None = None) -> None:
        """Optional BV Audit rows: None is absent; priority 'inherit' is present NULL.

        ``present_value`` is the initial value. With
        ``present_value_access="commandable"`` (the default) it sets
        Relinquish_Default and the priority array starts empty, so
        Present_Value reads as that value until something is commanded; with
        "writable" or "read_only" it sets Present_Value directly. ``None``
        keeps the object type's default.

        Access, Value_Source and profile keywords as on ``add_analog_value``,
        ``alarm_value`` and the delays as on ``BACnetServer.add_binary_value``."""
        ...
    def add_audit_reporter(self, instance: int, name: str, *, audit_level: Literal["none", "audit_config", "audit_all"], auditable_operations: int, issue_confirmed_notifications: bool = False) -> None:
        """Add an Audit Reporter for ``source_audit_reporter`` to select
        (#2348). ``audit_level`` and ``auditable_operations`` (bit n for
        AuditOperation n) are required, as on
        ``BACnetServer.configure_audit_reporters``, and filter what the
        node reports. Peers can't change them through an endpoint. A
        Reporter that ``source_audit_reporter`` doesn't select records
        nothing."""
        ...
    def add_group(
        self,
        instance: int,
        name: str,
        members: Optional[
            list[tuple[ObjectIdentifier, list[tuple[PropertyIdentifier, Optional[int]]]]]
        ] = None,
    ) -> None:
        """Group whose Present_Value is rebuilt from ``members`` on each read.

        ``members`` has the ``read_property_multiple`` spec shape. A member
        with no properties, or one reporting a group's Present_Value, raises
        ValueError naming its position and the rule. Any property identifier
        is taken, those ASHRAE assigns above 4194303 included. Indexes
        outside unsigned32 raise OverflowError.
        """
        ...

    def start(self) -> Awaitable[None]:
        """Admit one serial owner; second start while running raises BacnetError."""
        ...

    def close(self) -> Awaitable[None]:
        """Join earlier startup and cleanup; idempotent and safe after cancellation."""
        ...

    def __aenter__(self) -> Awaitable[MstpEndpoint]: ...
    def __aexit__(
        self,
        _exc_type: Any = None,
        _exc_val: Any = None,
        _exc_tb: Any = None,
    ) -> Awaitable[None]: ...

    def client(self) -> Awaitable[BACnetClient]:
        """The ``BACnetClient`` on this endpoint's serial link (#2617): the
        standalone class, with all its calls, on the endpoint's one address.
        While it runs, each call returns the same object; once its ``stop()``
        has finished, a fresh one. Its ``stop()`` and ``async with`` exit end
        the client role alone; the endpoint's close stops it too, and calls
        in flight end as a stopping client's do. RuntimeError before start,
        after close, and while the last client is still stopping or its stop
        failed (the error names the cause). On an endpoint built with
        ``source_audit_reporter``, the endpoint audits the client's reads
        and writes (#2617).

        Its requests wait for this node's token, as the server role's
        answers do."""
        ...

    def server(self) -> Awaitable[BACnetServer]:
        """The ``BACnetServer`` the endpoint's node runs on its serial
        link (#2617), as ``BipEndpoint.server()`` gives one. Its answers
        wait for this node's token, as the client's requests do."""
        ...

    def local_address(self) -> Awaitable[str]:
        """Station MAC as a decimal string."""
        ...

    def status(self) -> Awaitable[EndpointStatus]:
        """Bounded snapshot (RuntimeError before start/after close)."""
        ...

    def broadcast_i_am(self) -> Awaitable[None]:
        """Broadcast one I-Am (MS/TP local broadcast)."""
        ...

    @property
    def device_instance(self) -> int: ...
    @property
    def vendor_id(self) -> int: ...
    @property
    def protocol_revision(self) -> int:
        """The Protocol_Revision the Device claims: the constructor's
        ``protocol_revision`` (#2846)."""
        ...

# ---------------------------------------------------------------------------
# Owned B/IP routing (#1858)
# ---------------------------------------------------------------------------

@final
class BipRouterPort:
    """Immutable unopened B/IP port configuration; network_number is 1..65534.

    Port 0 requests an ephemeral UDP port. Mode is normal unless bbmd or
    foreign_device is explicitly supplied; supplying both raises ValueError.
    Bbmd's default refusal of foreign-device registrations is unchanged.
    Invalid IPv4 addresses raise ValueError; out-of-range integers raise
    OverflowError. Construction opens no socket.

    For B/IP, ``interface`` accepts an IPv4 literal or the exact OS interface
    name (the adapter friendly name on Windows), resolved once, at
    construction, to one usable IPv4 address; ``broadcast_address`` is not
    derived from it. See "Selecting an interface" in docs/python-api.md.

    ``isolated=True`` keeps the port apart from the router's other isolated
    ports (#2716): the router carries nothing between two isolated ports and
    hides each from the other, while both still reach the ordinary ports.
    A request from one isolated port for one device behind another draws
    Reject-Message-To-Network, reason 1, which a client raises at once as
    ``BacnetNetworkRejectError`` (#2724); a broadcast is dropped quietly. One
    isolated port alone changes nothing. It limits transit only and is no
    trust level for a port; see "Isolated ports" in docs/python-api.md.
    """
    def __new__(cls, network_number: int, *, interface: str = "0.0.0.0", port: int = 47808, broadcast_address: str = "255.255.255.255", bbmd: Bbmd | None = None, foreign_device: ForeignDevice | None = None, isolated: bool = False) -> BipRouterPort: ...
    @property
    def network_number(self) -> int: ...
    @property
    def interface(self) -> str: ...
    @property
    def port(self) -> int: ...
    @property
    def broadcast_address(self) -> str: ...
    @property
    def mode(self) -> Literal["normal", "bbmd", "foreign_device"]: ...
    @property
    def isolated(self) -> bool:
        """Whether the router keeps this port apart from its other isolated ports."""
        ...

@final
class RouterPortInfo:
    """Frozen owned snapshot of an actual started B/IP port."""
    @property
    def index(self) -> int: ...
    @property
    def network_number(self) -> int: ...
    @property
    def mac(self) -> bytes: ...
    @property
    def address(self) -> str: ...

@final
class RouterRoute:
    """Frozen copied route; reachability is effective when captured."""
    @property
    def network_number(self) -> int: ...
    @property
    def port_index(self) -> int: ...
    @property
    def is_direct(self) -> bool: ...
    @property
    def next_hop(self) -> bytes | None: ...
    @property
    def reachability(self) -> Literal["reachable", "busy", "unreachable"]: ...

@final
class RouterCleanupFailure:
    """Frozen cause details from the retained native cleanup outcome."""
    @property
    def network_number(self) -> int | None: ...
    @property
    def port_index(self) -> int | None: ...
    @property
    def kind(self) -> Literal["transport", "worker"]: ...
    @property
    def message(self) -> str: ...
    @property
    def errno(self) -> int | None: ...
    @property
    def error_class(self) -> ErrorClass | None: ...
    @property
    def error_code(self) -> ErrorCode | None: ...
    @property
    def reason(self) -> RejectReason | AbortReason | None:
        """A remote Reject's ``RejectReason`` or Abort's ``AbortReason``."""
        ...
    @property
    def worker(self) -> str | None: ...

class BacnetRouterCloseError(BacnetError):
    """A settled cleanup failure. The router retains it and prevents restart."""
    failures: tuple[RouterCleanupFailure, ...]

@type_check_only
class RouterControlTotals(TypedDict):
    """One wire-control class's decisions since the router started:
    ``deny_total`` counts every denial, ``policy_deny_total`` those the
    hardened policy made with no authorizer to ask."""
    allow_total: int
    deny_total: int
    policy_deny_total: int

@type_check_only
class RouterControlCounters(TypedDict):
    """The router's wire-control decisions by class, the Rust
    ``ControlDecisionCounters`` field names: route announcements
    (``i_am``), routing-table answers (``init_ack``), updates
    (``init_mgmt``) and queries from another network (``init_query``),
    flow control (``busy``, ``available``), rejects and I-Could-Be-Router
    offers."""
    i_am: RouterControlTotals
    init_ack: RouterControlTotals
    init_mgmt: RouterControlTotals
    busy: RouterControlTotals
    available: RouterControlTotals
    reject: RouterControlTotals
    i_could_be: RouterControlTotals
    init_query: RouterControlTotals

@type_check_only
class RouterCounters(TypedDict):
    """``BACnetRouter.counters()``: every Rust router ``Counters`` field
    under its own name, totals since this start that saturate at 2**64-1
    and name no peer, and the wire-control decisions under ``control``."""
    address_length_drops: int
    global_broadcast_dadr_drops: int
    broadcast_pdu_type_drops: int
    group_dadr_drops: int
    malformed: int
    bad_messages: int
    unknown_port: int
    hop_count_drops: int
    denied: int
    unroutable_rejects: int
    rejects: int
    solicitations: int
    write_failures: int
    egress_too_long: int
    refused: int
    undrained: int
    busy_announced: int
    available_announced: int
    duplicate_drops: int
    own_source_drops: int
    not_next_hop: int
    originated: int
    isolated_drops: int
    isolated_refusals: int
    source_behind_other_port_drops: int
    control: RouterControlCounters

@final
class BACnetRouter:
    """Own B/IP forwarding across one to 255 uniquely numbered ports.

    This binding has no other transport types and no wire-control
    authorizer. The first asynchronous method binds the object to the
    running asyncio loop; another loop raises RuntimeError.

    Keyword-only ``application=True`` gives the router's own application
    entity out as one port (#2071, #3191); without it the router only
    forwards. Run a client and a Device on the port with
    ``BACnetNode.router(router, instance)``, or a client alone with
    ``BACnetClient(transport="router", router=router)``. Each start of the
    router makes one port, for one node or one client, which takes it when
    it starts. The port is spent from then on, also when that start fails
    after it opened the link or the node closes: restart the router, with
    ``close()`` and ``start()``, for another. Closing the router ends the
    port: requests on it then fail with BacnetStateError. The
    network-control receiver stays internal.

    Successful awaited close/context exit joins router and transport cleanup.
    Cancellation removes only a waiter: await close to observe the barrier.
    A cleanup failure raises BacnetRouterCloseError with retained cause details;
    subsequent close/start calls re-expose the failure without retry. Restart
    is supported only after successful cleanup. Destruction requests best-effort
    cleanup on the shared runtime; it is not an awaited cleanup guarantee.
    """
    def __new__(
        cls,
        ports: Sequence[BipRouterPort],
        *,
        application: bool = False,
        remote_table_updates: bool = False,
        next_hop_rejects: bool = False,
        control_policy: Literal["permissive", "hardened"] = "permissive",
    ) -> BACnetRouter:
        """The router's own options (#2725), Rust's ``RouterOptions``, apply at
        each start. ``remote_table_updates=True`` takes an
        Initialize-Routing-Table update that arrives from another network
        (it carries an SNET), which the router otherwise drops and counts
        in ``denied``: turn it on only for a site that manages router tables
        from a station on another network. ``next_hop_rejects=True`` lets a
        received Reject-Message-To-Network change a learned route only when
        it comes from that route's next router; one from another router is
        still passed on and counted in ``not_next_hop``. ``control_policy``
        is ``"permissive"`` (the default), which admits the wire controls
        that change routes, or ``"hardened"``, which denies every protected
        one, route announcements and table updates among them, since this
        binding installs no authorizer: the router then keeps its direct
        routes and learns none from the wire, so only its directly attached
        networks are reachable. Another policy raises ValueError, as does
        ``"hardened"`` beside ``remote_table_updates=True`` or
        ``next_hop_rejects=True``: it denies every routing-table update and
        every reject, so neither option could ever apply. A flag that isn't
        a bool raises TypeError."""
        ...
    @property
    def application(self) -> bool:
        """Whether the router gives its application entity out as a port."""
        ...
    @property
    def remote_table_updates(self) -> bool:
        """Whether the router takes routing-table updates from another network."""
        ...
    @property
    def next_hop_rejects(self) -> bool:
        """Whether only a route's next router may change it with a reject."""
        ...
    @property
    def control_policy(self) -> Literal["permissive", "hardened"]:
        """The wire-control policy."""
        ...
    def start(self) -> Awaitable[None]:
        """Start; duplicate start raises RuntimeError. Native startup errors
        retain their exception class and errno. An unsuccessful native start
        finishes rollback before reporting its original error."""
        ...
    def close(self) -> Awaitable[None]: ...
    def __aenter__(self) -> Awaitable[BACnetRouter]: ...
    def __aexit__(self, exc_type: Any = None, exc_value: Any = None, traceback: Any = None) -> Awaitable[None]:
        """Await cleanup and preserve a context-body exception as primary.
        A secondary cleanup failure remains observable through later close."""
        ...
    def ports(self) -> Awaitable[list[RouterPortInfo]]:
        """Copy actual addresses in input order; raises RuntimeError before
        start or after close begins. Snapshots survive close."""
        ...
    def routes(self) -> Awaitable[list[RouterRoute]]:
        """Copy direct/learned routes; raises RuntimeError before start or
        after close begins. No lock or wall-clock timestamp is exposed."""
        ...
    def counters(self) -> Awaitable[RouterCounters]:
        """Copy the router's counts since this start (#2725), zero at each
        start; raises RuntimeError before start or after close begins.
        ``isolated_drops`` counts frames whose way on lay between two
        isolated ports, and ``isolated_refusals`` route changes refused
        because an isolated port sent them (``BipRouterPort(isolated=True)``).
        ``source_behind_other_port_drops`` counts frames whose source network
        the table places behind another port than the one they came in on
        (#2837). ``denied`` counts protected controls the policy refused and remote
        table updates dropped; ``control`` has each class's decisions. All
        are read as of one moment, so a policy denial in ``control`` shows
        with its ``denied`` (#2843)."""
        ...
