//! A B/IPv6 node's neighbour state (Annex U.5): which B/IPv6 address each
//! peer's VMAC is at, the resolutions of the VMACs it lacks, and the checks
//! that keep a binding from being taken by a forged claim.
//!
//! [`Neighbours`] is the whole of it, as plain state: it reads no clock,
//! sends nothing, logs nothing and draws no random number. The hosted
//! B/IPv6 transport of `bacnet-transport` drives it under a lock; the
//! node's receive rules, the start-up collision probe and foreign-device
//! registration are still that transport's.
//!
//! - A send asks [`Neighbours::route`] where its NPDU goes. For a VMAC the
//!   table lacks, the answer is a wait under a [`ResolutionId`], or a queued
//!   copy of the NPDU ([`Hold`]).
//! - Each datagram that names a peer goes to [`Neighbours::learn`], which
//!   applies the binding rules below and ends the waits it answers.
//! - The host's driver calls [`Neighbours::poll`] when woken and at the
//!   deadline the last poll gave ([`Due::next`]), and sends what is due:
//!   Address-Resolutions, Virtual-Address-Resolutions, and the queued NPDUs
//!   whose VMAC resolved.
//! - After each call that can end a wait the host drains
//!   [`Neighbours::poll_action`] and passes each [`Action`] to whatever
//!   waits under its id.
//! - [`Neighbours::take_counters`] drains the [`Counters`].
//!
//! # Bindings
//!
//! A VMAC is bound to the address it was first heard or resolved at
//! (#2837). What a later claim does depends on how it was heard
//! ([`Heard`]) and comes back as a [`Learn`]:
//!
//! - A VMAC the table lacks is bound, if there is room; one bound at the
//!   same address is heard again.
//! - A binding known only from a forwarded message defends nothing: the
//!   first datagram that names the VMAC from another address moves it.
//! - A binding whose address ever spoke for it stays on a datagram sent to
//!   this node from another address ([`Learn::Conflict`]). The address on
//!   file is then asked, by unicast, and the binding moves to the claimant
//!   only when nothing answers for [`RESOLUTION_TIMEOUT`].
//! - On a datagram sent to a group such a binding stays while its address
//!   was heard directly within [`BINDING_WINDOW`], and moves at once after
//!   that: a group datagram starts no check.
//! - An address carried in a forwarded message never moves a binding, and
//!   never takes an address that belongs to another VMAC
//!   ([`Learn::Taken`]).
//! - Another VMAC bound to exactly the claim's address gives way to a
//!   datagram from that address.
//!
//! # Bounds
//!
//! Everything is bounded, so a flood of sends to VMACs nobody answers, or of
//! datagrams from sources nobody knows, costs a fixed amount of memory and
//! of requests: the table ([`MAX_VMAC_TABLE_ENTRIES`], with a share per
//! source, [`MAX_PER_ADDRESS`] and [`MAX_PER_PREFIX`]), the resolutions
//! ([`MAX_RESOLVING`]), the waits ([`MAX_WAITERS`],
//! [`MAX_WAITERS_PER_VMAC`]), the queued NPDUs ([`MAX_QUEUED`],
//! [`MAX_QUEUED_PER_VMAC`]), the reverse lookups ([`MAX_VIRTUAL`]) and the
//! checks of contested bindings ([`MAX_CHALLENGES`],
//! [`MAX_CHALLENGES_PER_CLAIMANT`]). A defended peer is never evicted for a
//! newcomer (#2971).
//!
//! # Allocation
//!
//! The module needs an allocator: the table holds up to 4,096 peers in
//! ordered maps, which no firmware image wants as a static array, and the
//! queued NPDUs are owned copies. The maps are `BTreeMap`s, since peers
//! choose the VMACs and addresses that key them. [`Neighbours::learn`]
//! allocates for a new peer and [`Neighbours::route`] for a new resolution,
//! a new wait or a queued NPDU; hearing a known peer again and sending to
//! one allocate nothing. [`Neighbours::poll`] returns its lists in new
//! `Vec`s, which are empty, and so unallocated, when nothing is due.

mod counters;
mod neighbours;
mod table;

pub use bacnet_bip_codec::ipv6::Bip6Vmac;
pub use counters::Counters;
pub use neighbours::{
    Action, Closed, Due, Failure, Hold, Learned, Limit, MAX_CHALLENGES,
    MAX_CHALLENGES_PER_CLAIMANT, MAX_QUEUED, MAX_QUEUED_PER_VMAC, MAX_RESOLVING, MAX_VIRTUAL,
    MAX_WAITERS, MAX_WAITERS_PER_VMAC, Neighbours, RESOLUTION_ATTEMPTS, RESOLUTION_INTERVAL,
    RESOLUTION_TIMEOUT, ResolutionId, Route, VirtualRoute,
};
pub use table::{
    BINDING_WINDOW, CHALLENGE_HOLDOFF, Heard, Learn, MAX_PER_ADDRESS, MAX_PER_PREFIX,
    MAX_UNREACHABLE, MAX_VMAC_TABLE_ENTRIES, OnLink, REVALIDATE_AFTER, UNREACHABLE_FOR,
};

/// The Random Device Instance VMAC that the random octets `octets` give, for
/// a node that has no Device instance to derive one from or whose VMAC
/// collided (H.7.2): the top two bits are set to `01`, which no Device
/// instance's VMAC has. The host draws the octets; this crate has no random
/// source.
///
/// ```
/// use bacnet_bip_core::bip6::{random_vmac, Bip6Vmac};
///
/// assert_eq!(random_vmac([0xFF, 0x12, 0x34]), Bip6Vmac::new([0x7F, 0x12, 0x34]));
/// assert_eq!(random_vmac([0x00, 0x00, 0x00]), Bip6Vmac::new([0x40, 0x00, 0x00]));
/// ```
#[must_use]
pub const fn random_vmac(octets: [u8; 3]) -> Bip6Vmac {
    let [high, middle, low] = octets;
    Bip6Vmac::new([(high & 0x3F) | 0x40, middle, low])
}

#[cfg(test)]
mod binding_tests;
#[cfg(test)]
mod resolve_tests;
#[cfg(test)]
mod table_tests;
#[cfg(test)]
mod testing;
