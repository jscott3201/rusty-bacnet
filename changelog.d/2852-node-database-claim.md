---
section: Fixed
---
- A node given a database that claims another protocol revision than its
  identity is refused as it is built, before its link opens, with the database
  handed back; its start used to find it after a BACnet/SC hub was dialled
  (#2852).
