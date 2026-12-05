---
section: Migration notes
---
- **Raw rows (Rust API, #2944):** a `RawRow` value is `Bytes`, not
  `Vec<u8>`: call `.to_vec()` where a `Vec<u8>` is needed, and build one with
  `Bytes::from(vec)`. A value slices the whole answer it came in, so copy it
  out with `Bytes::copy_from_slice` before keeping it long.
