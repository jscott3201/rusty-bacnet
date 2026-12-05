---
section: Changed
---
- **Breaking (Rust and Python API):** a confirmed request that its client's
  stop, or its link's stop or lost connection, ends before an answer is the
  new `Error::RequestCutOff { sent }`, saying whether any of it may have gone
  out, where it was `Error::Encoding` text; so does Python's message (#1833).
