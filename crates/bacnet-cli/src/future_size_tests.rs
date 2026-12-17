//! Bounds on the sizes of the futures a one-shot command nests (#2656).
//!
//! The one-shot dispatch awaits each command in an arm of its own, and a
//! debug build gives every future an async fn awaits one or two stack slots
//! the size of that whole future, in the fn's poll frame, without sharing
//! them between arms. On dev at 171799d3c `execute_command`'s future was
//! 6,984 bytes for a BACnet/SC client and its poll frame 353,600 bytes, on
//! the main thread under every command: a `read` over BACnet/SC needed
//! 640 KiB of a 1 MiB stack on macOS. Now each command's future, its
//! target's resolution and each session in `cli_main` are created in a frame
//! of its own and boxed (`heap::boxed`), and that `read` needs 288 KiB.
//!
//! A command arm that awaits its future inline puts that future back in
//! the dispatch's state, which these bounds catch. They do not catch a box
//! made from an already built future (`Box::pin(cmd(..))`), which leaves the
//! state small and puts a full-size temporary back in the poll frame: only
//! CI's 1 MiB stack step sees that. The bounds are the sizes with
//! this change (debug, 64-bit, Rust 1.99.0) on macOS arm64, plus 32 bytes.
//! A change that has to grow a future past its bound first shows CI's
//! 1 MiB stack step still passes on Windows, then moves the bound. A
//! toolchain bump can move these layouts too, either way: one that trips a
//! bound means measuring the sizes on dev again with the new compiler and
//! setting the bounds from those, not a regression to chase here.
//!
//! `cli_main` takes the command line boxed, but still holds values built
//! from it, such as the transport arguments, whose paths are 8 bytes wider
//! on Windows (an `OsString` keeps a UTF-8 flag beside the bytes), so its
//! bound is checked on Linux and macOS only; the dispatch holds no path.

use std::future::Future;

use bacnet_transport::bip::BipTransport;

use super::*;

/// `execute_command`'s future was 472 bytes for B/IP and BACnet/SC clients.
const DISPATCH_BOUND: usize = 472 + 32;

/// `execute_bip_command`'s future was 232 bytes.
const BIP_DISPATCH_BOUND: usize = 232 + 32;

/// `cli_main`'s future was 2,448 bytes when it held the command line
/// inline. It takes it boxed since #2667, and was 1,320 bytes then (Rust
/// 1.99.0, with and without the CLI's optional features), measured on
/// macOS arm64 as every bound here was. Linux checks it too: the 2,448
/// bound, measured the same way, held there (#2656), and CI's first run
/// of this one is its check on Linux. The BACnet/SC key-exchange
/// surfaces (#2871), the policy in the transport arguments it holds among
/// them, brought it to 1,360 bytes, measured the same way with the CLI's
/// features as CI builds them (sc-tls, pcap, serial, mcp): the base moved
/// by 40. #2928: three `u64` millisecond counts in `ClientConfig` became
/// `Duration`s, 8 bytes more each, so a client grew by 24 bytes, and
/// `cli_main` holds three clients: 72 more, 1,432 bytes.
#[cfg(not(windows))]
const MAIN_BOUND: usize = 1_432 + 32;

/// `run_sc_cert`'s future was 376 bytes for B/IP and BACnet/SC clients
/// (#2852): `sc_cert::run` boxes the step's own future, so this one holds
/// a pointer to it. Awaiting the step inline would bring it back to the
/// size of the step's future.
#[cfg(all(feature = "tui", not(windows)))]
const SC_CERT_RUN_BOUND: usize = 376 + 32;

/// [`SC_CERT_RUN_BOUND`] on Windows, where it was 416 bytes for a B/IP
/// client, measured on CI's Windows x86_64 runner: the profile's desk it
/// holds across the step keeps paths and open files, whose types are
/// wider there.
#[cfg(all(feature = "tui", windows))]
const SC_CERT_RUN_BOUND: usize = 416 + 32;

/// The `sc-cert` step's own future (`sc_cert::send`, #2852), which
/// `sc_cert::run` boxes, was 4,352 bytes for a B/IP client and 9,096 for a
/// BACnet/SC client, measured with the CLI's features as CI builds them
/// (sc-tls, pcap, serial, mcp); it holds the port read and the stage's
/// requests.
#[cfg(feature = "tui")]
const SC_CERT_STEP_BIP_BOUND: usize = 4_352 + 32;

/// [`SC_CERT_STEP_BIP_BOUND`] for a BACnet/SC client.
#[cfg(all(feature = "tui", feature = "sc-tls"))]
const SC_CERT_STEP_SC_BOUND: usize = 9_096 + 32;

/// The size of the future `f` returns, without calling it.
#[cfg(not(windows))]
fn returns1<A, F: Future>(_: impl FnOnce(A) -> F) -> usize {
    size_of::<F>()
}

/// The size of the future a function of three arguments returns, without
/// calling it.
fn returns3<A, B, C, F: Future>(_: impl FnOnce(A, B, C) -> F) -> usize {
    size_of::<F>()
}

/// [`returns3`] for a function of four arguments.
fn returns4<A, B, C, D, F: Future>(_: impl FnOnce(A, B, C, D) -> F) -> usize {
    size_of::<F>()
}

/// [`returns3`] for a function of five arguments.
#[cfg(feature = "tui")]
fn returns5<A, B, C, D, G, F: Future>(_: impl FnOnce(A, B, C, D, G) -> F) -> usize {
    size_of::<F>()
}

fn within(name: &str, size: usize, bound: usize) {
    assert!(
        size <= bound,
        "{name}'s future is {size} bytes, over {bound}"
    );
}

#[test]
fn the_one_shot_futures_stay_within_their_bounds() {
    within(
        "execute_command::<BipTransport>",
        returns3(execute_command::<BipTransport>),
        DISPATCH_BOUND,
    );
    #[cfg(feature = "sc-tls")]
    within(
        "execute_command::<ScTransport>",
        returns3(
            execute_command::<
                bacnet_transport::sc::ScTransport<bacnet_transport::sc_tls::TlsWebSocket>,
            >,
        ),
        DISPATCH_BOUND,
    );
    within(
        "execute_bip_command",
        returns4(execute_bip_command),
        BIP_DISPATCH_BOUND,
    );
    #[cfg(not(windows))]
    within("cli_main", returns1(cli_main), MAIN_BOUND);
}

/// The `sc-cert` step's futures (#2852): the one the dispatch boxes, and
/// the step's own, which that one boxes. Every size is printed and
/// checked before the test fails, so one run on a platform gives them all.
#[cfg(feature = "tui")]
#[test]
fn the_sc_cert_step_s_futures_stay_within_their_bounds() {
    use crate::commands::write::{run_sc_cert, sc_cert};
    let mut over = Vec::new();
    let mut check = |name: &str, size: usize, bound: usize| {
        eprintln!("{name}'s future is {size} bytes, bound {bound}");
        if size > bound {
            over.push(format!("{name}'s future is {size} bytes, over {bound}"));
        }
    };
    check(
        "run_sc_cert::<BipTransport>",
        returns3(run_sc_cert::<BipTransport>),
        SC_CERT_RUN_BOUND,
    );
    check(
        "sc_cert::send::<BipTransport>",
        returns5(sc_cert::send::<BipTransport>),
        SC_CERT_STEP_BIP_BOUND,
    );
    #[cfg(feature = "sc-tls")]
    {
        type Sc = bacnet_transport::sc::ScTransport<bacnet_transport::sc_tls::TlsWebSocket>;
        check(
            "run_sc_cert::<ScTransport>",
            returns3(run_sc_cert::<Sc>),
            SC_CERT_RUN_BOUND,
        );
        check(
            "sc_cert::send::<ScTransport>",
            returns5(sc_cert::send::<Sc>),
            SC_CERT_STEP_SC_BOUND,
        );
    }
    assert!(over.is_empty(), "{}", over.join("; "));
}
