---
section: Added
---
- **CLI:** `--sc-authentication any-supported|ml-dsa-required`, refused where
  it does nothing, or the profile key `authentication` sets the SC
  authentication policy (`connection.authentication_policy` in `sc-check
  --connect` JSON); `ml-dsa-required` needs `--sc-key-exchange
  hybrid-required` (#2872).
