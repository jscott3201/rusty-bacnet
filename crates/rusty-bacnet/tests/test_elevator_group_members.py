"""add_elevator_group's members: Group_Mode, Landing_Calls and
Landing_Call_Control are served only for a group with a Lift (#2961)."""

from __future__ import annotations

import asyncio
import unittest

from rusty_bacnet import (
    BACnetServer,
    BacnetProtocolError,
    ErrorCode,
    ObjectIdentifier,
    ObjectType,
    PropertyIdentifier,
)

LIFT_ROWS = (
    PropertyIdentifier.GROUP_MODE,
    PropertyIdentifier.LANDING_CALLS,
    PropertyIdentifier.LANDING_CALL_CONTROL,
)


class ElevatorGroupMembersTests(unittest.TestCase):
    def test_lift_rows_follow_the_members(self) -> None:
        asyncio.run(self._exercise())

    async def _exercise(self) -> None:
        server = BACnetServer(
            device_instance=503_024,
            device_name="Elevator Group Members",
            interface="127.0.0.1",
            port=0,
            broadcast_address="127.0.0.1",
        )
        lift = ObjectIdentifier(ObjectType.LIFT, 1)
        escalator = ObjectIdentifier(ObjectType.ESCALATOR, 1)
        server.add_elevator_group(1, "Lifts", members=[lift, escalator])
        server.add_elevator_group(2, "Escalators", members=[escalator])
        server.add_elevator_group(3, "Empty")
        await server.start()
        try:
            group = ObjectIdentifier(ObjectType.ELEVATOR_GROUP, 1)
            for prop in LIFT_ROWS:
                await server.read_property(group, prop)
            for instance in (2, 3):
                other = ObjectIdentifier(ObjectType.ELEVATOR_GROUP, instance)
                for prop in LIFT_ROWS:
                    with self.subTest(instance=instance, property=prop):
                        with self.assertRaises(BacnetProtocolError) as raised:
                            await server.read_property(other, prop)
                        self.assertEqual(
                            raised.exception.error_code, ErrorCode.UNKNOWN_PROPERTY.to_raw()
                        )
        finally:
            await server.stop()


if __name__ == "__main__":
    unittest.main()
