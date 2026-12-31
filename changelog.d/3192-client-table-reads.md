---
section: Fixed
---
- **Python API:** a cancelled `BACnetClient.read_bdt()` or `read_fdt()` frees
  its request at once; the same read started next was refused as already in
  flight (#3192).
