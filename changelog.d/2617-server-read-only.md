---
section: Added
---
- **Python API:** `mutation_policy="read_only"` on `BACnetServer` refuses peers' writes, creates and
  deletes and answers COV subscriptions, the stance of the Rust `read_only_server()`; `BACnetNode`
  takes it too (#2617).
