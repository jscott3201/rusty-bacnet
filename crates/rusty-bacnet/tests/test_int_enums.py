"""All 21 BACnet enumerations are IntEnum classes (#1816, #2580, #2930).

Members are ints: they compare equal to their numbers, hash like them and go
wherever an int goes, so an enumerated value read from a device equals the
member that names it. A value without a name is a pseudo-member of its class.
Object constructors take a member or an int for ``units``, and a raised error's
``error_class`` and ``error_code`` are members. test_enum_arguments.py has
which arguments take what.
"""

from __future__ import annotations

import asyncio
import copy
import enum
import pickle
import unittest

import rusty_bacnet
from rusty_bacnet import (
    AbortReason, AcknowledgmentFilter, AuditOperation, BACnetClient, BACnetServer,
    BacnetProtocolError, EnableDisable, EngineeringUnits, EnrollmentSummaryEventStateFilter,
    ErrorClass, ErrorCode, EventState, EventType, LifeSafetyOperation, MessagePriority,
    NotifyType, ObjectIdentifier, ObjectType, Polarity, PropertyIdentifier, PropertyValue,
    ReinitializedState, RejectReason, Reliability, Segmentation, VTClass,
)

# Each class and the largest number its field holds.
CLASSES = {
    **dict.fromkeys([
        AcknowledgmentFilter, AuditOperation, EnableDisable, EngineeringUnits,
        EnrollmentSummaryEventStateFilter, EventState, EventType, LifeSafetyOperation,
        MessagePriority, NotifyType, ObjectType, Polarity, PropertyIdentifier,
        ReinitializedState, Reliability, VTClass,
    ], 2**32 - 1),
    ErrorClass: 2**16 - 1,
    ErrorCode: 2**16 - 1,
    RejectReason: 2**8 - 1,
    AbortReason: 2**8 - 1,
    Segmentation: 2**8 - 1,
}


class IntEnumClassTests(unittest.TestCase):
    def test_every_enumeration_of_the_module_is_one(self) -> None:
        self.assertEqual(len(CLASSES), 21)
        self.assertEqual(
            {cls for cls in vars(rusty_bacnet).values()
             if isinstance(cls, type) and hasattr(cls, "from_raw")},
            set(CLASSES),
        )

    def test_members_are_ints_that_equal_their_numbers(self) -> None:
        for cls in CLASSES:
            with self.subTest(enum=cls.__name__):
                self.assertTrue(issubclass(cls, enum.IntEnum))
                self.assertEqual(cls.__module__, "rusty_bacnet")
                for member in cls:
                    self.assertIsInstance(member, int)
                    self.assertEqual(member, int(member))
                    self.assertEqual(member.to_raw(), int(member))
                    self.assertEqual(hash(member), hash(int(member)))
                    self.assertIs(cls(int(member)), member)
                    self.assertIs(cls.from_raw(int(member)), member)
                    self.assertIs(cls[member.name], member)
                    self.assertEqual(repr(member), f"{cls.__name__}.{member.name}")
                    self.assertEqual(str(member), str(int(member)))

    def test_known_values(self) -> None:
        self.assertEqual(EngineeringUnits.DEGREES_CELSIUS, 62)
        self.assertEqual(ErrorClass.PROPERTY, 2)
        self.assertEqual(ErrorCode.UNKNOWN_OBJECT, 31)
        self.assertEqual(RejectReason.UNRECOGNIZED_SERVICE, 9)
        self.assertEqual(AbortReason.SEGMENTATION_NOT_SUPPORTED, 4)
        self.assertEqual((Polarity.NORMAL, Polarity.REVERSE), (0, 1))
        self.assertEqual((ObjectType.DEVICE, PropertyIdentifier.PRESENT_VALUE), (8, 85))
        self.assertEqual((EventState.HIGH_LIMIT, Segmentation.NO_SEGMENTATION), (3, 3))
        self.assertEqual({31: "found"}[ErrorCode.UNKNOWN_OBJECT], "found")
        self.assertEqual((ErrorClass.OBJECT, ErrorCode.UNKNOWN_OBJECT), (1, 31))

    def test_a_value_without_a_name_is_a_pseudo_member(self) -> None:
        for cls, top in CLASSES.items():
            with self.subTest(enum=cls.__name__):
                named = {int(member) for member in cls}
                raw = next(n for n in (200, 1000, top) if n not in named)
                value = cls.from_raw(raw)
                self.assertIs(type(value), cls)
                self.assertEqual(value, raw)
                self.assertEqual(cls(raw), value)
                self.assertIsNone(value.name)
                self.assertEqual(value.to_raw(), raw)
                self.assertEqual(repr(value), f"{cls.__name__}({raw})")
                for copied in [
                    copy.copy(value),
                    copy.deepcopy(value),
                    *(pickle.loads(pickle.dumps(value, p))
                      for p in range(pickle.HIGHEST_PROTOCOL + 1)),
                ]:
                    self.assertIs(type(copied), cls)
                    self.assertEqual(copied, value)

    def test_a_number_outside_the_range_is_refused(self) -> None:
        for cls, top in CLASSES.items():
            for raw in (-1, top + 1):
                with self.subTest(enum=cls.__name__, raw=raw), self.assertRaises(ValueError):
                    cls.from_raw(raw)


class MigrationTests(unittest.TestCase):
    """The rows of #2930's migration table: what changed for the 15 classes
    whose members weren't ints. The first three changes raise no error."""

    def test_text_is_the_number(self) -> None:
        self.assertEqual((str(ObjectType.DEVICE), f"{ObjectType.DEVICE}"), ("8", "8"))
        self.assertEqual(ObjectType.DEVICE.name, "DEVICE")
        self.assertEqual(f"{ObjectType.DEVICE!r}", "ObjectType.DEVICE")

    def test_a_member_with_number_zero_is_false(self) -> None:
        for zero in (ObjectType.ANALOG_INPUT, EventState.NORMAL, EnableDisable.ENABLE):
            with self.subTest(member=repr(zero)):
                self.assertFalse(zero)
                self.assertIsNotNone(zero)
        self.assertTrue(ObjectType.DEVICE)

    def test_members_of_different_classes_with_one_number_are_equal(self) -> None:
        self.assertEqual(ObjectType.DEVICE, PropertyIdentifier.ALL)
        self.assertEqual({ObjectType.DEVICE: "type", PropertyIdentifier.ALL: "property"},
                         {8: "property"})

    def test_from_raw_raises_value_error(self) -> None:
        for wrong in (-1, 2**32, "DEVICE", None):
            with self.subTest(wrong=wrong), self.assertRaises(ValueError):
                ObjectType.from_raw(wrong)
        # A float is looked up by equality, so one that equals a member is taken.
        self.assertIs(ObjectType.from_raw(8.0), ObjectType.DEVICE)
        for wrong in (200.0, 8.5):
            with self.subTest(wrong=wrong), self.assertRaises(ValueError):
                ObjectType.from_raw(wrong)

    def test_the_repr_of_an_unnamed_value(self) -> None:
        self.assertEqual(repr(ObjectType(200)), "ObjectType(200)")


class ErrorPairInputTests(unittest.TestCase):
    """An (ErrorClass, ErrorCode) input takes members or ints in range: an
    int out of range is a ValueError, a value of the wrong type a
    TypeError. Both are refused before anything is sent."""

    def test_audit_result_range_and_type(self) -> None:
        client = BACnetClient.bip()
        device = lambda instance: {  # noqa: E731
            "kind": "device",
            "object_identifier": ObjectIdentifier(ObjectType.DEVICE, instance),
        }

        def send(result):
            notification = {
                "source_device": device(1),
                "operation": AuditOperation.READ,
                "target_device": device(2),
                "result": result,
            }
            return client.confirmed_audit_notification_typed(
                "127.0.0.1:47808", {"notifications": [notification]}
            )

        for result in [(2, 2**16), (ErrorClass.PROPERTY, -1)]:
            with self.subTest(result=result), self.assertRaises(ValueError):
                send(result)
        for result in [(True, 0), (ErrorClass.PROPERTY, "32")]:
            with self.subTest(result=result), self.assertRaises(TypeError):
                send(result)


class IntEnumApiTests(unittest.IsolatedAsyncioTestCase):
    async def test_units_take_a_member_or_an_int(self) -> None:
        server = BACnetServer.bip(9873, interface="127.0.0.1", port=0)
        server.add_analog_input(1, "Member", units=EngineeringUnits.DEGREES_CELSIUS)
        server.add_analog_input(2, "Int", units=62)
        server.add_analog_value(3, "Unnamed", units=EngineeringUnits.from_raw(1000))
        await server.start()
        try:
            units = PropertyIdentifier.UNITS
            for oid, expected in [
                (ObjectIdentifier(ObjectType.ANALOG_INPUT, 1), 62),
                (ObjectIdentifier(ObjectType.ANALOG_INPUT, 2), 62),
                (ObjectIdentifier(ObjectType.ANALOG_VALUE, 3), 1000),
            ]:
                self.assertEqual(
                    await server.read_property(oid, units),
                    PropertyValue.enumerated(expected),
                )
        finally:
            await server.stop()

    async def test_a_decoded_enumerated_value_equals_its_member(self) -> None:
        server = BACnetServer.bip(9876, interface="127.0.0.1", port=0)
        server.add_analog_value(1, "Sensor")
        oid = ObjectIdentifier(ObjectType.ANALOG_VALUE, 1)
        await server.start()
        try:
            await server.set_reliability_local(oid, Reliability.NO_SENSOR)
            address = await server.local_address()
            async with BACnetClient.bip(interface="127.0.0.1", port=0,
                                        broadcast_address="127.0.0.1") as client:
                for prop, member in [
                    (PropertyIdentifier.OBJECT_TYPE, ObjectType.ANALOG_VALUE),
                    (PropertyIdentifier.RELIABILITY, Reliability.NO_SENSOR),
                    (PropertyIdentifier.EVENT_STATE, EventState.FAULT),
                ]:
                    with self.subTest(member=repr(member)):
                        read = await asyncio.wait_for(client.read_property(address, oid, prop), 3)
                        self.assertEqual(read.value, member)
                        self.assertEqual(read, PropertyValue.enumerated(member))
                        # The value itself stays a plain int.
                        self.assertIs(type(read.value), int)
        finally:
            await server.stop()

    async def test_a_raised_error_carries_members(self) -> None:
        server = BACnetServer.bip(9874, interface="127.0.0.1", port=0)
        await server.start()
        try:
            missing = ObjectIdentifier(ObjectType.ANALOG_INPUT, 99)
            with self.assertRaises(BacnetProtocolError) as raised:
                await asyncio.wait_for(
                    server.read_property(missing, PropertyIdentifier.PRESENT_VALUE), 3
                )
        finally:
            await server.stop()
        error = raised.exception
        self.assertIs(error.error_class, ErrorClass.OBJECT)
        self.assertIs(error.error_code, ErrorCode.UNKNOWN_OBJECT)
        # Plain-int comparisons keep working.
        self.assertEqual((error.error_class, error.error_code), (1, 31))
        self.assertIsInstance(error.error_code, int)


if __name__ == "__main__":
    unittest.main()
