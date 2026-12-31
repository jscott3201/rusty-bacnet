---
section: Fixed
---
- **Rust API:** `bacnet_device_core::report::Reporter` takes a `now` earlier
  than the latest one passed in as that latest one, so a host clock that
  steps back no longer shortens a lifetime, re-arms a resend early or moves
  the next deadline back (#2999).
