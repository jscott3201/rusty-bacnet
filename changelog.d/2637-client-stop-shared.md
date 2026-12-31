---
section: Changed
---
- **Rust API:** `BACnetClient::stop` takes `&self`, so a shared client can be
  stopped while others hold it. A request made after that is refused as
  closed; one under way ends cut off or with the link's stopped error (#2637).
