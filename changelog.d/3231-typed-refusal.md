---
section: Added
---
- `Error::Together(TogetherError)` in `bacnet-types` is a request held back from the ones kept together, with nothing sent (#3231). `bacnet-ops` gives it as `OpsError::Together`, and as `Answer::Together` for a question of which device answers at an address.
