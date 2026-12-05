---
section: Migration notes
---
- **Raw rows (Rust API, #2944):** a `RawRow` value is `Bytes`, not
  `Vec<u8>`, and so are those of `Snapshot::rows`, `Sample::values` and
  `raw::rpm_rows`: call `.to_vec()` where a `Vec<u8>` is needed, and build
  one with `Bytes::from(vec)`. Only a ReadPropertyMultiple value is a slice
  of the whole answer it came in: copy it out with `Bytes::copy_from_slice`
  before keeping it long.
