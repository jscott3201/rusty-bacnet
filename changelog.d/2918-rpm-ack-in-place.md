---
section: Changed
---
- A server encodes ReadPropertyMultiple results straight into its reply
  (no four buffers per row), looks each object up once and checks each value
  once, and decodes the request before the database read guard, so a
  malformed one isn't kept waiting by a writer. Clients don't copy the
  values (#2918).
