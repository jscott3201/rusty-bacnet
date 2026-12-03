---
section: Added
---
- `ObjectDatabase::is_served` says whether a server or an endpoint serves
  the database, which is when its claimed Protocol_Revision is fixed; and
  `ChannelObject::set_protocol_revision` tells a Channel inside an
  application's own wrapper type the claim (#2846).
