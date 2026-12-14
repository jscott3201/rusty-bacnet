---
section: Migration notes
---
- **Device.watch timers (Python API, #2930):** `dev.watch(points,
  lifetime=60, poll_interval=2.5)` is `dev.watch(points, lifetime_ms=60_000,
  poll_interval_ms=2500)`, and `watch.lifetime` / `watch.poll_interval` are
  `watch.lifetime_ms` / `watch.poll_interval_ms`, ints of milliseconds. The
  old keywords raise TypeError and the old attributes AttributeError.
