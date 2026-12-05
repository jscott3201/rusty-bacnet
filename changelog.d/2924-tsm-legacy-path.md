---
section: Changed
---
- **Breaking (Rust API):** `bacnet_client::tsm::Tsm` loses `new`,
  `allocate_invoke_id`, `release_invoke_id` and `register_transaction`, the
  per-destination invoke-ID path a running client no longer used. Every
  transaction leases its ID from the node's coordinator (#2924).
