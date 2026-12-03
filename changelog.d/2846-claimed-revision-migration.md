---
section: Migration notes
---
- **Claimed revision (Rust API, wire, #2846):** a device with Color or
  Color Temperature objects, a lighting trim or a colour link builds its
  identity `.with_protocol_revision(ProtocolRevision::R24)` and adds its
  Device first. At 22 Protocol_Object_Types_Supported is 63 bits.
  `PROTOCOL_REVISION` is `ProtocolRevision::DEFAULT`;
  `SUPPORTED_OBJECT_TYPES` is `supported_object_types(claim)`.
  **Python API:** pass `protocol_revision=24` to `BACnetServer`.
