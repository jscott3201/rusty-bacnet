---
section: Migration notes
---
- **First contact by instance (Rust, CLI, MCP, #2824):** `device(n)` sends one
  Who-Is and asks each claim, and may fail as `OpsError::NotConfirmed`,
  `Ambiguous` or `TableFull`; match `NotConfirmed { answer, placing, .. }`.
  The desk's `Caller` gains `claim_refusal` and `unsent_text`. MCP refuses as
  `unconfirmed-device`.
