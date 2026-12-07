---
section: Added
---
- `bacnet_transport::link`: one spec per data link (`BipLink`, `Bip6Link`,
  `ScHubLink`, `ScSocketLink`, `MstpLink`, `Prebuilt`) that checks the
  link's settings without I/O and opens the transport with its handles,
  behind the sealed `LinkSpec` trait (#2928).
