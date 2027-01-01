---
section: Migration notes
---
- **Tool, MCP and PICS types (Rust API, #2852, #2973, #2979):**
  `bacnet_mcp::policy::PlanGrant::covers` takes `(object_type, property)`
  where it took a property; a match on `bacnet_tool::safety::FrontEnd` needs
  a `Cli` arm; `PicsScTls::declares_a_role` is gone.
