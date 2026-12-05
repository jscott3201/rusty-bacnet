---
section: Fixed
---
- **Wire:** the Ethernet transport's answer to an LLC TEST command echoes
  only the information field its length field covers, not the frame's
  padding, and a frame shorter than its length field is not answered: the
  public `ethernet::check_llc_control` now returns `None` for it (#2851).
