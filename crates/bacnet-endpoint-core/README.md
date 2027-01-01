# bacnet-endpoint-core

Shared outbound transaction coordination and single-owner APDU ingress for the
[Rusty BACnet](https://github.com/jscott3201/rusty-bacnet) workspace.
[`coordinator::OutboundTransactionCoordinator`] leases device-wide invoke IDs
and matches decoded responses to their owning operation. [`endpoint_ingress`]
classifies incoming APDUs into bounded role queues above one network layer.
[`segmented_request`] reassembles segmented Confirmed-Requests on the answering
side, without I/O: the full server's receiver, and the full client's.
Applications that need a complete client/server lifecycle can use
`bacnet-endpoint`; this crate provides the underlying coordination components.

This hosted crate requires `std` and allocating state. It depends on Tokio,
`bacnet-network` and `bacnet-transport`, including when only the synchronous
coordinator is used. It has no alloc-only or no-heap profile.

## Quickstart from development source

This dependency block assumes an application directory beside a checkout named
`rusty-bacnet`. These paths refer to development source, not a published crate
version; adjust them for another layout. Every crate used by the program is a
direct dependency.

```toml
[dependencies]
bacnet-endpoint-core = { path = "../rusty-bacnet/crates/bacnet-endpoint-core" }
bacnet-encoding = { path = "../rusty-bacnet/crates/bacnet-encoding" }
bacnet-types = { path = "../rusty-bacnet/crates/bacnet-types" }
```

Reserve one requester lease and locally construct its WriteProperty SimpleACK.
Admitting the terminal response claims its delivery slot; completion releases
the exact lease. This program performs local correlation bookkeeping using a
synthetic APDU. It sends no request and opens no transport or network socket.

```rust
use bacnet_encoding::apdu::{Apdu, SimpleAck};
use bacnet_endpoint_core::coordinator::{
    AdmissionOutcome, CanonicalPeer, LeaseMetadata, OutboundTransactionCoordinator,
    ReleaseOutcome, TerminalPolicy,
};
use bacnet_types::enums::ConfirmedServiceChoice;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let coordinator = OutboundTransactionCoordinator::new();
    let peer = CanonicalPeer::direct(&[2]);
    let token = coordinator.reserve(LeaseMetadata::requester(
        peer.clone(),
        ConfirmedServiceChoice::WRITE_PROPERTY,
        TerminalPolicy::SimpleAck,
    ))?;
    let response = Apdu::SimpleAck(SimpleAck {
        invoke_id: token.invoke_id(),
        service_choice: ConfirmedServiceChoice::WRITE_PROPERTY,
    });

    let admission = match coordinator.admit(&peer, &response)? {
        AdmissionOutcome::Admitted(admission) => admission,
        other => panic!("expected the reserved response, got {other:?}"),
    };
    assert_eq!(admission.token(), token);
    assert_eq!(
        coordinator.admit(&peer, &response)?,
        AdmissionOutcome::DuplicateTerminal,
    );
    assert_eq!(coordinator.complete(token)?, ReleaseOutcome::Released);
    assert_eq!(coordinator.active_count()?, 0);
    Ok(())
}
```

## Ownership and limits

The coordinator has one device-wide pool of 256 invoke IDs. Made with
[`coordinator::OutboundTransactionCoordinator::with_reserves`], it keeps part
of the pool for each lease owner: either may always hold up to its reserve,
and beyond it borrows what the other's reserve doesn't keep, so the client
role and the server role of one node never take each other's share. A node
with both roles keeps [`coordinator::REQUESTER_RESERVE`] (128) and
[`coordinator::NOTIFICATION_RESERVE`] (64);
[`coordinator::OutboundTransactionCoordinator::new`] keeps nothing back.
[`coordinator::OutboundTransactionCoordinator::room`] says what an owner
could lease now. Local generation
tokens distinguish successive leases for cleanup, but do not distinguish stale
on-wire responses after invoke-ID reuse: the generation is not carried in the
response. Admission does not release a lease; its owner must complete, cancel
or release the exact token. Peer and service matching are correlation checks,
not authentication. Routed source addresses remain claims, not credentials.

Each coordinator method holds a synchronous mutex only while inspecting or
updating its in-memory state. The example needs no Tokio runtime, but the
crate's ingress and asynchronous notification facilities still depend on Tokio.
[`endpoint_ingress::EndpointIngress`] owns network ingress and bounded role
classification; it does not provide the endpoint's application lifecycle or
full standalone-server service dispatch. It never waits for a role queue, and
a full one never ends classification: what finds no room is dropped, counted
by class ([`endpoint_ingress::IngressDropCounters`]) and logged at most once
per [`endpoint_ingress::DROP_LOG_INTERVAL`]. An Unconfirmed-Request may fill
the request queue only down to a quarter of it, which stays for confirmed
requests; given the endpoint's coordinator
([`endpoint_ingress::EndpointIngress::with_coordinator`]), an answer no
lease holds may fill the answer queue only down to a quarter kept for
answers its leases hold. A queue of one keeps no reserve.

## A client seat

[`seat::ClientSeat`] shares the endpoint's started network layer and its
coordinator with a full client, which `bacnet-client` runs on it in place of
a transport of its own. Ingress hands the seat what is the client's: a copy
of each Unconfirmed-Request, each ConfirmedCOVNotification, the answers whose
lease [`coordinator::OutboundTransactionCoordinator::holder_of`] reads as a
full client's, and the network controls. It never waits for the seat: a full
queue is skipped and counted. Its queue has three tiers: copies of
Unconfirmed-Requests fill at most half of it, Confirmed-Requests to the
client all but its last quarter, and answers to the client's requests all
of it. The module's documentation has the whole rule and how the link stops
around a seat.

The example establishes local lease and duplicate-terminal behavior. It does
not exercise network delivery, transport security, firmware, or a physical
device, and does not establish BACnet conformance.

## Features and documentation

The one Cargo feature, `test-support`, holds hooks for other crates' tests
and is not for production builds. The docs.rs profile uses
`--no-default-features` on `x86_64-unknown-linux-gnu`; this does not remove the
crate's hosted `std`, Tokio or allocation requirements. This README is also the
crate landing page, so its Rust program is checked as a doctest.
