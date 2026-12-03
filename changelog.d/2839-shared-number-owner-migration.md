---
section: Migration notes
---
- **Network number (#2839):** a server or endpoint with no configured
  port number learns it 15 to 18 s after it hears a Network-Number-Is
  (a server asks only then), and not while no node answers
  What-Is-Network-Number: configure the port. The router check listens
  3 s at least; an unasked announcement no longer raises the quality.
  `NetworkNumberOwner` and `ClientOptions::with_number_window` are gone:
  use `bacnet_network::network_number::NumberOwner`.
