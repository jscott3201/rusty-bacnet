---
section: Changed
---
- A confirmed request reads its APDU timeout, retries and segment timeout from
  the client's configuration rather than under the transaction state
  machine's lock, which it no longer takes for that on every request (#2896).
