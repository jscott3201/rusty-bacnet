---
section: Security
---
- **Breaking (Rust and Python API):** a character string shows with `\"`,
  `\\` and `\u{..}` for its quotes, backslashes and control or hidden
  characters, so device text can't imitate a confirmation's two values or
  reach a terminal raw, and the value grammar reads that form back (#2993).
