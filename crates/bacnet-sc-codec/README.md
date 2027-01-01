# bacnet-sc-codec

The BVLC message codec of BACnet Secure Connect in
[rusty-bacnet](https://github.com/jscott3201/rusty-bacnet): the wire format
of the messages that BACnet/SC nodes and hubs send each other over a WebSocket
(Annex AB.2 of ASHRAE 135), and nothing above it. WebSockets, TLS, connection
state, heartbeats and failover belong to the layer that uses it, such as
`bacnet-transport`, which re-exports this crate's message types as
`bacnet_transport::sc_frame`.

- `#![no_std]` with a global allocator; no I/O, no clock, no async. The
  only dependencies are `bacnet-types`, for the error codes, and `bytes`.
- `ScMessage`: one decoded message, with its payload (`Bytes`) and its
  destination and data options. `decode_sc_message` reads the `Bytes` of
  one WebSocket message without panicking and reports the offset of what
  it refuses; the payload is a slice of that input, not a copy.
  `encode_sc_message` writes a message into a `BytesMut` and cannot fail.
- `ScOption::new` builds a header option and refuses a type or a data
  length the wire cannot state, so the encoder never clamps or masks one.
- `ScFunction` keeps a function code it doesn't know as `Unknown`, so a
  receiver can answer it.
- `decode_sc_bvlc_result` reads a BVLC-Result's payload into an ACK or a
  NAK with its error class, code and details.
- The checks `bacnet-transport` runs on a decoded message before it acts
  on it are here too, in a hidden `admission` module. It is not a stable
  API: its shape is settled with the BACnet/SC node core.

## Features

- `test-support`: wire fixtures for tests of code built on the crate. Not
  a stable API.

## Example

```rust
use bacnet_sc_codec::{ScFunction, ScMessage, decode_sc_message, encode_sc_message};
use bytes::{Bytes, BytesMut};

let message = ScMessage {
    function: ScFunction::EncapsulatedNpdu,
    message_id: 0x1234,
    originating_vmac: None,
    destination_vmac: Some([0x02, 0, 0, 0, 0, 0x07]),
    dest_options: Vec::new(),
    data_options: Vec::new(),
    payload: Bytes::from_static(&[0x01, 0x00]),
};
let mut wire = BytesMut::new();
encode_sc_message(&mut wire, &message);
assert_eq!(wire[..4], [0x01, 0x04, 0x12, 0x34]);
assert_eq!(decode_sc_message(&wire.freeze()).unwrap(), message);
```
