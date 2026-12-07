---
section: Migration notes
---
- **Tool file publish (Rust API, #2921):** drop the first argument of `bacnet_tool::safety::file::publish`,
  calling `publish(path, text, create)`; the temporary file is now `.NAME.PID.COUNT.tmp` beside `path`.
