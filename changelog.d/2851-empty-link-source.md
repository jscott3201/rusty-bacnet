---
section: Fixed
---
- The router core and the network layer drop a frame whose link-layer
  source is empty, as they drop one over 18 octets, instead of answering
  it with a unicast to no node (#2851).
