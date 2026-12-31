---
section: Fixed
---
- The write ledger takes properties above 4194303, such as a BACnet/SC port's primary hub address or a default colour temperature, so the TUI, one-shot writes and MCP can send them; a write it can't record is refused before anyone is asked to confirm it (#3332).
