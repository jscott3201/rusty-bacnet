---
section: Migration notes
---
- **bacnet-ops reads (Rust API, #2560):** `engine.read(instance, object,
  wanted)` is `device.read_object(object, wanted)`, a `Result<ObjectRead,
  OpsError>`; `engine.read_property(instance, ..)` is `device.read((object,
  property))`, a `Value` whose `raw` holds the octets; match `OpsError`, with
  `e.unreachable()` and `e.timed_out()`; rename `RowError` to `PropertyError`.
  [Values, readings and
  OpsError](docs/rust-api.md#values-readings-and-opserror) has the table.
