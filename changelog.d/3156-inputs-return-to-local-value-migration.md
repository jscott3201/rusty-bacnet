---
section: Migration notes
---
- **Input updates out of service (Rust and Python API, #3156):**
  `set_present_value_local` no longer fails with WRITE_ACCESS_DENIED on an
  Input whose Out_Of_Service is TRUE. An application that used the error to
  notice that state reads Out_Of_Service instead, and one that set the value
  again after the return to service can stop.
