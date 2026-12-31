---
section: Migration notes
---
- **Input updates out of service (Rust and Python API, #3156):**
  `set_present_value_local` no longer fails with WRITE_ACCESS_DENIED on an
  Input whose Out_Of_Service is TRUE. Code that used the error to notice that
  state reads Out_Of_Service instead, and code that set the value again after
  the return can stop. Python's `add_analog_input` takes `present_value=None`
  by default, not 0.0; the Input still starts at 0.0.
