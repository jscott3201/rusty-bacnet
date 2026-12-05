---
section: Migration notes
---
- **Password throttle (#2915):** a tool or test that sends more than five wrong
  DCC or ReinitializeDevice passwords from one source now sees the right one
  refused too; give such a server a roomier `PasswordThrottle` (Python
  `password_throttle={"per_source": (capacity, refill_interval_ms)}`).
  Exhaustive `ServerConfig` and `DccOutcomeCounters` literals need the new
  fields.
