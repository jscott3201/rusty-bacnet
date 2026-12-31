---
section: Added
---
- **Rust API, Python API:** A node counts the network-number messages it
  dropped because their queue was full (`number_control_full_drops`, in
  `ClassifierCounters` and `BACnetNode.status()`), and logs full-queue drops
  when the 10-second log interval ends, not only at the next drop (#2640).
