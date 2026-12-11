---
section: Fixed
---
- The decode tree no longer shows a field running past its parent when the
  tag walk stops inside an element nested in a value its decoder reads
  whole: every field the walk stopped in now ends where the value's
  closing tag starts, not only the outermost one (#2851).
