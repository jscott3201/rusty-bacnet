//! Each link's keywords, described once (#2930): their names, types and
//! defaults, and the reader that checks them.
//!
//! `BACnetNode`, `BACnetClient` and `BACnetServer` each have a constructor
//! per link, written by a macro of the class's own that adds the keywords
//! its links share. [`link_keywords`] calls that macro with one link's list
//! and reader, so a link takes the same keywords on all three classes.

/// Call the constructor macro `$then` with `$head`, then with the link's
/// reader and its keywords, each `name: type`, `= default` unless it is
/// required. The reader takes the interpreter and the keywords in this
/// order, checks them without I/O and returns the link's settings.
///
/// A router is no link here: it is one object, the first argument of the
/// constructors on it, with no keywords of its own.
macro_rules! link_keywords {
    (bip, $then:ident! { $( $head:tt )* }) => {
        $then! {
            $( $head )*
            crate::node::links::bip_link {
                interface: &str = "0.0.0.0",
                port: u16 = 0xBAC0,
                broadcast_address: &str = "255.255.255.255",
                share_port_by_address: bool = false,
                share_wildcard_port: bool = false,
                bbmd: Option<PyRef<'_, crate::bip_options::PyBbmd>> = None,
                foreign_device: Option<PyRef<'_, crate::bip_options::PyForeignDevice>> = None,
                multicast: Option<PyRef<'_, crate::bip_options::PyMulticast>> = None,
            }
        }
    };
    (ipv6, $then:ident! { $( $head:tt )* }) => {
        $then! {
            $( $head )*
            crate::node::links::ipv6_link {
                interface: &str,
                port: u16 = 0xBAC0,
                share_wildcard_port: bool = false,
                foreign_device: Option<PyRef<'_, crate::bip_options::PyForeignDevice>> = None,
            }
        }
    };
    (sc, $then:ident! { $( $head:tt )* }) => {
        $then! {
            $( $head )*
            crate::node::links::sc_link {
                hub: &str,
                vmac: Vec<u8>,
                device_uuid: Vec<u8>,
                ca_cert: &str,
                client_cert: &str,
                client_key: &str,
                heartbeat_interval_ms: u64 = 30000,
                heartbeat_timeout_ms: u64 = 60000,
                reconnect: Option<PyRef<'_, crate::sc_reconnect::PyScReconnect>> = None,
                failover_hub: Option<String> = None,
                connect_timeout_ms: Option<u64> = None,
                key_exchange: &str = "prefer-hybrid",
                peer_chain_limit: usize = 4,
                hub_name_check: &str = "required",
                hub_key_pins: Option<Vec<String>> = None,
                authentication: &str = "any-supported",
                npdu_per_origin_limit: Option<usize> = None,
                control_rate_limit: Option<(u32, u32)> = None,
            }
        }
    };
    (mstp, $then:ident! { $( $head:tt )* }) => {
        $then! {
            $( $head )*
            crate::node::links::mstp_link {
                serial_port: &str,
                mac: u8 = 1,
                baud: u32 = 38400,
                max_master: u8 = 127,
                max_info_frames: u8 = 1,
                extended_frames: bool = false,
                echo: bool = false,
                echo_grace_ms: Option<u32> = None,
                transmit_latency_pad_ms: Option<u32> = None,
                usage_timeout_ms: Option<u32> = None,
                reply_timeout_ms: Option<u32> = None,
            }
        }
    };
}

pub(crate) use link_keywords;
