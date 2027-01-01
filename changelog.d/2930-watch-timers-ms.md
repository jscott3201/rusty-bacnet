---
section: Changed
---
- **Breaking (Python API):** a watch's timers are ints of milliseconds like
  every other timer: `watch_lifetime_ms` (whole seconds, 1000 to 28800000)
  and `watch_poll_interval_ms` (1000 to 3600000) on a client, `lifetime_ms`
  and `poll_interval_ms` on `Device.watch` and a `Watch` (#2930).
