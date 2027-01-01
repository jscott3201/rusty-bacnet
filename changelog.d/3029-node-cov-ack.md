---
section: Fixed
---
- **Wire:** A node whose Device lists the COV notification services
  acknowledges a confirmed one while no client is attached, where it rejected
  it as unrecognized, and counts it: `unclaimed_cov_notifications`, in Python
  `server_seat_unclaimed_cov_notifications` (#3029).
