---
section: Added
---
- A watch may name an address and an instance: it takes values only from that
  device there. Rust: `device.point("ai:1")?.exactly(1234)?`
  (`watch::Binding::Exactly`); Python: `device.watch(points, instance=1234)`
  (#3234).
