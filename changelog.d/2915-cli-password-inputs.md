---
section: Added
---
- `bacnet control` and `bacnet reinit` take the device password from
  `--password-stdin`, from `BACNET_PASSWORD`, or from a prompt that doesn't
  echo when `--password` has no value, so it needn't sit in `ps` or shell
  history; each source refuses an empty or over-long password (#2915).
