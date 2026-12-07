---
section: Added
---
- `bacnet_transport::link`: one spec per data link (`BipLink`, `Bip6Link`,
  `ScHubLink`, `ScSocketLink`, `MstpLink`, `Prebuilt`) that holds the link's
  settings, checks them without I/O and opens the transport with its
  handles, behind the `LinkSpec` trait (#2928).
