---
section: Fixed
---
- Hex text no longer takes a sign: an MCP cursor or sealed write token, the
  MCP decode tool's octets, a MAC target such as `+f:00:00:00:00:00` and a
  write-ledger entry each read `+f` as the octet `0x0F`, and now refuse it
  (#2926).
