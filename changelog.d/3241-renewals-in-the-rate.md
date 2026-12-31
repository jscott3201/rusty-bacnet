---
section: Changed
---
- The renewals of a watch's subscriptions count in the request rate, so a
  burst of them no longer goes past it. While other requests wait, renewals
  take three of four places and the fourth goes to the oldest other request,
  on any network; first renewals are spread out (#3241).
