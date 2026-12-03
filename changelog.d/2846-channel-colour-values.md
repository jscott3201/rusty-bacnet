---
section: Changed
---
- **Breaking (wire):** a Channel of a device claiming Protocol_Revision 22
  or 23 refuses a write of an xy colour or a colour command to its
  Present_Value; a device claiming 24 takes them as before, and can't
  lower its claim while a Channel holds one (#2846).
