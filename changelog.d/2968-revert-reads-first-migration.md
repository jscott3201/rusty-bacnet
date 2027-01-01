---
section: Migration notes
---
- **Revert reads first (#2968):** a revert leaves an entry whose target no
  longer holds the value written. That can happen with no other writer, on a
  device that stores a value otherwise than the tool encodes it (character
  set, truncation, float resolution). A fresh write of the old value puts it
  back, at that write's tier, and closes the entry.
