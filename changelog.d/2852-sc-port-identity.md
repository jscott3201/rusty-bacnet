---
section: Changed
---
- **Breaking (Rust API):** On a BACnet/SC link, server and endpoint starts
  and the SC builders refuse an identity unless every SC port it declares
  carries the link's VMAC, and refuse a port declared VIRTUAL with a
  six-octet MAC, naming it; the link now refuses if any port differs (#2852).
