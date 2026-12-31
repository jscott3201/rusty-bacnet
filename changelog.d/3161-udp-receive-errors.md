---
section: Fixed
---
- A passing socket error no longer ends a B/IP or B/IPv6 transport's receive
  side. A read a signal interrupts, or an error about one datagram, is read
  past at once (in the TUI's capture too), a shortage after 100 ms; only 10 s
  of errors in a row end it (#3161, #3166, #3182).
