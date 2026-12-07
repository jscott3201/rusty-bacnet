---
section: Migration notes
---
- **`ScOption` (Rust API, #2919):** replace `ScOption { option_type,
  must_understand, data }` with `ScOption::new(option_type,
  must_understand, data)?`, and read the fields with `option_type()`,
  `must_understand()`, `data()` or `into_data()`.
