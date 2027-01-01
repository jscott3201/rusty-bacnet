---
section: Migration notes
---
- **Watch timers (Python API, #2930):** multiply seconds by 1000 and pass an
  int. A client's `watch_lifetime=300` is `watch_lifetime_ms=300_000` and
  `watch_poll_interval=2.5` is `watch_poll_interval_ms=2500`; on
  `Device.watch`, `lifetime=60` is `lifetime_ms=60_000` and
  `poll_interval=2.5` is `poll_interval_ms=2500`. The attributes of a client
  and a `Watch` are renamed the same way. An old keyword raises TypeError,
  an old attribute AttributeError.
