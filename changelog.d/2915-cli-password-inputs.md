---
section: Added
---
- `bacnet control` and `bacnet reinit` take the device password from
  `--password-stdin`, or for `--password` with no value from
  `BACNET_PASSWORD` and else a prompt that doesn't echo, so it needn't sit in
  `ps` or shell history; with no flag none is sent (#2915).
