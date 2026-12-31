---
section: Added
---
- **Python API:** `mutation_policy="read_only"` on `BACnetServer` and
  `BACnetNode` refuses peers' writes, creates and deletes and still answers
  COV subscriptions. **Rust API:** `bacnet_endpoint::read_only_allows` names
  what that stance lets through (#2617).
