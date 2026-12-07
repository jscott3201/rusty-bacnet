---
section: Added
---
- `RequestSettings` (`bacnet_types::request_settings`, also exported by
  `bacnet_client::client` and `bacnet_endpoint`): the APDU timeout, retries,
  segment timeout and pacing interval as one value of `Duration`s with one
  `validate` (#2928).
