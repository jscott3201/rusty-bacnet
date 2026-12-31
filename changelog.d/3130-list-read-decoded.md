---
section: Added
---
- **Rust API:** `bacnet_ops::client::ListRead` has a `decoded` field: false
  when an Object_List held a value that isn't an object identifier, or gave
  one element twice, so the list may miss objects (#3130).
