---
section: Migration notes
---
- **Typed names (Rust API, CLI, TUI, MCP, #2848):** rename
  `NetworkPortCommand::RESTART_SLAVE_DISCOVERY` to
  `RESTART_SUBORDINATE_DISCOVERY`. Type and expect the kebab-case forms of
  the new names, such as `kelvin` for `degrees-kelvin`,
  `restart-subordinate-discovery` and `watt-reactive-hours`; a config read
  through the `serde` feature takes only the new names.
