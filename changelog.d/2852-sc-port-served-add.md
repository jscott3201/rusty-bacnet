---
section: Changed
---
- `ObjectDatabase::add` refuses a BACnet/SC port at protocol revision 24 while
  a server or an endpoint serves the database: add it before the start, which
  gives it its certificates (#2852).
