---
section: Migration notes
---
- **ops discovery (Rust API, #2560):** write `engine.who_is(scope, range)` as
  `client.discover(Discover::from(scope).range(low..=high).wait(wait))`, or as
  `bacnet_ops::raw::who_is(client.low_level(), &scope, range)`, which carries
  no rate cap. `WhoIsScope` is `Scope`, and `Scope::Directed` takes a
  `bacnet_ops::Station` where it took a target string:
  `Station::local(&client.station_mac(text).await?)`, or
  `Station::routed(router, network, &mac)` past a router (#2599).
