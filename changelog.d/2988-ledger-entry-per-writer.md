---
section: Security
---
- The write ledger keeps each writer's changes apart: a revert puts back
  only what its writer changed and waits, naming the other writer, while
  their later change stands; a write after theirs, or at another address,
  is a new entry, so reverts unwind newest first (#2988).
