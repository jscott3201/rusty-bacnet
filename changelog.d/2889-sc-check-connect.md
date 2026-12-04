---
section: Added
---
- **CLI:** `bacnet sc-check --connect` dials the hub once after an inventory without errors and reports what TLS negotiated, or the failed phase with the TUI doctor's hint, in text or in the JSON document's new `connection` object (null without it); a failed dial or setup exits 5 (#2889).
