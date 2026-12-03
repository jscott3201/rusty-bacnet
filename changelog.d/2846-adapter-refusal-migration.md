---
section: Migration notes
---
- **Adapter hook (Rust API, #2846):** `with_object_adapter(..)?` no longer
  compiles, since `AdapterRefused` may hold the object taken out. Check
  first in the callback with `database::check_claim(claim, &wrapper)`. On a
  refusal, unwrap the original and `add` it, or write
  `.map_err(|refused| db.retire_refused(refused).0)?`. Don't drop the
  object: it still holds what it commanded.
