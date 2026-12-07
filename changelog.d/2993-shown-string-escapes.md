---
section: Security
---
- **Breaking (Rust and Python API):** a character string, a tag's name and
  a host name show quoted, with `\"`, `\\` and `\u{..}` for quotes,
  backslashes and control or hidden characters, so device text can't fake
  a confirmation's two values or reach a terminal raw; the grammar reads
  it back (#2993).
