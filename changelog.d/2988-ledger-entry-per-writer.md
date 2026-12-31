---
section: Security
---
- A revert could undo another writer's change to the same property. The write
  ledger now keeps each writer's changes apart: a revert puts back only its
  own writer's, and waits, naming the other writer, while their later change
  stands (#2988).
