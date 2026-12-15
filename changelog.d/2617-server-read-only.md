---
section: Added
---
- **Python API:** `BACnetServer(mutation_policy="read_only")` refuses peers' writes, creates and
  deletes and answers COV subscriptions, the stance of the Rust `read_only_server()`; the endpoint
  classes take it too (#2617).
