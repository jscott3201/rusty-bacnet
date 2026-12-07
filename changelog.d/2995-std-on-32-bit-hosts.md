---
section: Fixed
---
- `bacnet-types` with `std` compiles for 32-bit hosted targets such as
  `i686-pc-windows-msvc` and `wasm32-unknown-unknown`: its error type's
  32-bit size check now covers only builds without `std`, which firmware
  uses (#2995).
