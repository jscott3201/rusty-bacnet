---
section: Added
---
- New `bacnet-device-core` crate: a sans-IO request core over an
  `ObjectDatabase` (`no_std` with an allocator, or hosted). Its `Responder`
  lets firmware answer ReadProperty, ReadPropertyMultiple, WriteProperty,
  WritePropertyMultiple, Who-Is and Who-Has; `bacnet-server` runs on it
  (#2178).
