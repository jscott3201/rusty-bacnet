---
section: Changed
---
- **Breaking (Rust and Python API):** a confirmed request that a stop or a
  lost connection ends before an answer is the new `Error::RequestCutOff {
  sent }`, saying whether any may have gone out, where it was
  `Error::Encoding` text (an endpoint's: "endpoint shutdown"); so is Python's
  message (#1833).
