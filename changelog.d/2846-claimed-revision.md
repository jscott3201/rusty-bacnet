---
section: Changed
---
- **Breaking (Rust API, wire):** the claimed Protocol_Revision is a setting
  on the Device identity (22, the default, 23 or 24). The Device, the PICS
  and both "supported" bit strings follow it, and an object or standard
  property newer than the claim is refused when added, by its identifier
  (#2846).
