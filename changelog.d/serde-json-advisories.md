---
section: Security
---
- The locked `serde_json` moves to 1.0.157, past three advisories (RUSTSEC-2026-0649, -0650, -0659). The one that matters here is a stack overflow when parsing deeply nested JSON from an untrusted source, as the MCP server does.
