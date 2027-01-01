---
section: Security
---
- **Wire:** One datagram claiming a B/IPv6 peer's VMAC redirected its traffic.
  The VMAC now stays bound to the address it was heard at: a unicast frame
  from elsewhere is dropped, and the binding moves only if the old address
  doesn't answer, or was known only from a forwarded frame (#2837).
