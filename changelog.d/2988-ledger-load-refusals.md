---
section: Added
---
- **Rust API:** `bacnet_tool::safety::ledger::Fault::Writer` refuses a
  ledger file naming a writer no release writes, and
  `Origin::broken_rule` names the rule an origin breaks; `McpServer::new`
  and `Listener::bind` refuse such a principal before starting (#2988).
