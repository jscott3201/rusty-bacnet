---
section: Fixed
---
- The decode tree no longer shows a field running past its parent when damage
  stops the decoder inside a nested element: every field it stopped in ends
  where the enclosing value's closing tag starts (#2851).
