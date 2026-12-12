#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]
// Redundant with the workspace lint, but explicit: only `sys` may allow it
// (#1923).
#![deny(unsafe_code)]

/// Items for the targets whose libc has `getifaddrs`: the one walk over it
/// (`sys::ifaddrs`, #1884) and its callers.
macro_rules! with_getifaddrs {
    ($($item:item)*) => {
        $(
            #[cfg(any(
                target_os = "linux",
                target_os = "l4re",
                target_os = "android",
                target_os = "emscripten",
                target_vendor = "apple",
                target_os = "freebsd",
                target_os = "dragonfly",
                target_os = "openbsd",
                target_os = "netbsd",
                target_os = "solaris",
                target_os = "illumos",
                target_os = "haiku",
                target_os = "nto",
                target_os = "hurd",
                target_os = "fuchsia",
            ))]
            $item
        )*
    };
}

/// Items for the targets with no interface list: neither `getifaddrs` nor
/// Windows.
macro_rules! without_interface_list {
    ($($item:item)*) => {
        $(
            #[cfg(not(any(
                windows,
                target_os = "linux",
                target_os = "l4re",
                target_os = "android",
                target_os = "emscripten",
                target_vendor = "apple",
                target_os = "freebsd",
                target_os = "dragonfly",
                target_os = "openbsd",
                target_os = "netbsd",
                target_os = "solaris",
                target_os = "illumos",
                target_os = "haiku",
                target_os = "nto",
                target_os = "hurd",
                target_os = "fuchsia",
            )))]
            $item
        )*
    };
}

pub mod any;
pub mod bbmd;
pub mod bbmd_lookup;
pub mod bip;
#[cfg(feature = "ipv6")]
#[cfg_attr(docsrs, doc(cfg(feature = "ipv6")))]
pub mod bip6;
pub mod bvll;
mod direct_response;
#[cfg(feature = "ethernet")]
#[cfg_attr(docsrs, doc(cfg(feature = "ethernet")))]
pub mod ethernet;
mod io_context;
pub mod link;
mod local_addresses;
pub mod loopback;
pub mod mstp;
#[cfg(feature = "serial")]
#[cfg_attr(docsrs, doc(cfg(feature = "serial")))]
pub mod mstp_serial;
mod npdu_channel;
mod peer_text;
pub mod port;
mod port_ownership;
/// Reruns a test whose reserved port another process takes (#2225).
#[cfg(test)]
// Only the loopback multicast tests rerun, and they run on Linux and macOS.
#[cfg_attr(
    not(any(target_os = "linux", target_vendor = "apple")),
    allow(dead_code)
)]
#[path = "../../bacnet-endpoint/tests/support/port_retry.rs"]
mod port_retry;
mod principal;
mod rate_table;
// Shared with the workspace's other crates; not API for applications.
#[doc(hidden)]
pub mod runtime_clock;
pub mod sc;
pub mod sc_frame;
#[cfg(feature = "sc-tls")]
#[cfg_attr(docsrs, doc(cfg(feature = "sc-tls")))]
pub mod sc_hub;
mod sc_limits;
#[cfg(feature = "sc-tls")]
#[cfg_attr(docsrs, doc(cfg(feature = "sc-tls")))]
pub mod sc_tls;
pub(crate) mod stopping;
mod sys;
pub mod tap;
#[cfg(feature = "sc-tls")]
mod tcp_connect;
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub mod test_transport;
#[cfg(feature = "sc-tls")]
mod tls_reject;
mod udp_metadata;
pub mod warn_throttle;

#[cfg(test)]
mod log_capture;
#[cfg(test)]
#[path = "rb07_provenance_tests.rs"]
mod rb07_provenance_tests;
