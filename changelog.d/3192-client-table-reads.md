---
section: Fixed
---
- **Python API:** a cancelled `BACnetClient.read_bdt()` or `read_fdt()` frees its request at once: the same read
  started next was refused as already in flight. A read cut off by a node's `close()` raises `BacnetStateError`
  (`not_running`) (#3192).
