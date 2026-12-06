---
section: Security
---
- The B/IPv6 neighbour table holds 16 peers per on-link address and 1,024 per off-link /64 (a newcomer past its source's share is dropped), never replaces a peer heard directly in the last 5 minutes, and answers a Virtual-Address-Resolution without learning its sender (#2971).
