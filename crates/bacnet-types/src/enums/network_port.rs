// ===========================================================================
// Network port enums (Clause 12.56)
// ===========================================================================

bacnet_enum! {
    /// BACnet data link/network type (Clause 12.56 (Network_Type)).
    pub struct NetworkType(u32);

    const ETHERNET = 0;
    const ARCNET = 1;
    const MSTP = 2;
    const PTP = 3;
    const LONTALK = 4;
    const IPV4 = 5;
    const ZIGBEE = 6;
    const VIRTUAL = 7;
    /// Dropped from the standard in protocol revision 18 (Clause 21); named so
    /// an older device's value still decodes.
    const NON_BACNET = 8;
    const IPV6 = 9;
    const SERIAL = 10;
    /// BACnet/SC (Addendum 135-2020cc).
    const SECURE_CONNECT = 11 => 24;
}

bacnet_enum! {
    /// IP addressing mode for a NetworkPort (Clause 12.56).
    pub struct IPMode(u32);

    const NORMAL = 0;
    const FOREIGN = 1;
    const BBMD = 2;
}

bacnet_enum! {
    /// Commands for a NetworkPort object (Clause 12.56 (Command)).
    pub struct NetworkPortCommand(u32);

    const IDLE = 0;
    const DISCARD_CHANGES = 1;
    const RENEW_FD_REGISTRATION = 2;
    /// Named for the MS/TP role terms of Addendum 135-2020ce.
    const RESTART_SUBORDINATE_DISCOVERY = 3;
    const RENEW_DHCP = 4;
    const RESTART_AUTONEGOTIATION = 5;
    const DISCONNECT = 6;
    const RESTART_PORT = 7;
    // 8-9: Addendum 135-2020cc.
    const GENERATE_CSR_FILE = 8 => 24;
    const VALIDATE_CHANGES = 9 => 24;
    /// Added by Addendum 135-2020bx, which numbered it 8. The 135-2024
    /// errata summary of 2026-06-10 (item 16) keeps 8 and 9 for the two
    /// commands above and puts this one at 10. The first 135-2024 print
    /// numbered the three differently and some stacks still follow it, so
    /// a peer may send 8 meaning this command.
    const RESTART_DEVICE_DISCOVERY = 10 => 27;
}

bacnet_enum! {
    /// State of a BACnet/SC connection, the value of the property-states
    /// choice `sc-connection-state` (extended choice 258), from Addendum
    /// 135-2020cc.
    /// Not the transport's own connection state,
    /// `bacnet_transport::sc::ScConnectionState`.
    pub struct ScConnectionState(u32);

    const NOT_CONNECTED = 0 => 24;
    const CONNECTED = 1 => 24;
    const DISCONNECTED_WITH_ERRORS = 2 => 24;
    const FAILED_TO_CONNECT = 3 => 24;
}

bacnet_enum! {
    /// State of a BACnet/SC hub connector, the value of the property-states
    /// choice `sc-hub-connector-state` (extended choice 259), from Addendum
    /// 135-2020cc.
    pub struct ScHubConnectorState(u32);

    const NO_HUB_CONNECTION = 0 => 24;
    const CONNECTED_TO_PRIMARY = 1 => 24;
    const CONNECTED_TO_FAILOVER = 2 => 24;
}

bacnet_enum! {
    /// Quality of a NetworkPort's network number (Clause 12.56 (Network_Number_Quality)).
    pub struct NetworkNumberQuality(u32);

    const UNKNOWN = 0;
    const LEARNED = 1;
    const LEARNED_CONFIGURED = 2;
    const CONFIGURED = 3;
}

bacnet_enum! {
    /// Protocol level of a NetworkPort (Clause 12.56).
    pub struct ProtocolLevel(u32);

    const PHYSICAL = 0;
    const PROTOCOL = 1;
    const BACNET_APPLICATION = 2;
    const NON_BACNET_APPLICATION = 3;
}

bacnet_enum! {
    /// Status of the last Channel write operation (Clause 12.53).
    pub struct WriteStatus(u32);

    const IDLE = 0;
    const IN_PROGRESS = 1;
    const SUCCESSFUL = 2;
    const FAILED = 3;
}
