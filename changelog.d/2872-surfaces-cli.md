---
section: Added
---
- **CLI:** `--sc-authentication any-supported|ml-dsa-required` and the
  profile key `authentication` set the BACnet/SC authentication policy.
  `ml-dsa-required` needs `--sc-key-exchange hybrid-required`, and the flag
  is refused where it would do nothing (#2872).
