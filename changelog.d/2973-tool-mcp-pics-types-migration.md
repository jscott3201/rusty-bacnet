---
section: Migration notes
commit: 17e185d18645937b3e7377d340c4f01458601259
---
- **Tool, MCP and PICS types (Rust API, #2852, #2973, #2979):**
  `bacnet_mcp::policy::PlanGrant::covers` takes `(object_type, property)`
  where it took a property; a match on `bacnet_tool::safety::FrontEnd` needs
  a `Cli` arm; `PicsScTls::declares_a_role` is gone.
