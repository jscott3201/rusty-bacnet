---
section: Fixed
---
- A passing socket error no longer ends a B/IP or B/IPv6 transport's receive side: one about a single datagram (a closed port, an unreachable host) is read past at once, a shortage or an unknown error after 100 ms, and only 10 s of those in a row end it (#3161).
