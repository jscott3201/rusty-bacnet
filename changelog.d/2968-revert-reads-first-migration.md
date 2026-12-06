---
section: Migration notes
---
- **Revert reads first (#2968):** an entry is left, as no longer holding
  the value written, in two cases with no other writer: a whole-array entry
  from an older ledger with element writes folded under it, and a device
  that stores a value otherwise than the tool encodes it (character set,
  truncation, float resolution). A fresh write of the old value puts it
  back, at that write's tier, and closes the entry.
