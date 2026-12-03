---
section: Migration notes
---
- **Claimed revision (Rust API, wire, #2846):** a device with Color objects,
  a lighting trim or a colour link builds its identity
  `.with_protocol_revision(ProtocolRevision::R24)`; a database built by hand
  is made with `ObjectDatabase::with_protocol_revision(..)` of the same. At
  22 Protocol_Object_Types_Supported is 63 bits. `PROTOCOL_REVISION` is
  `ProtocolRevision::DEFAULT`; `SUPPORTED_OBJECT_TYPES` is
  `supported_object_types(claim)`. **Python API:** pass
  `protocol_revision=24` to `BACnetServer`.
