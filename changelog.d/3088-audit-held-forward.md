---
section: Fixed
---
- An Audit Log with Member_Of set now forwards the unconfirmed notifications it held while storage failed, once
  it stores them; an unconfirmed batch whose own write fails is held instead of lost; and an image failing after
  a kept journal copy keeps the storage locked and retries (#3088).
