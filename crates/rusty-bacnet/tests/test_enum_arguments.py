"""Which arguments take an enum member, now that every member is an int (#2930).

An argument that names an enum takes only a member of that class: a plain int
and a member of another enum are a TypeError. An argument that takes an enum or
an int (units, polarity, an error class and code pair) refuses a member of
another enum, or ``units=ObjectType.DEVICE`` would be unit 8. An argument that
is a plain number takes any int. Each test names its sites one by one, so a
site that stops checking fails on its own.
"""

from __future__ import annotations

import contextlib
import enum
import inspect
import socket
import unittest
from unittest import mock

from rusty_bacnet import (
    AcknowledgmentFilter, AuditOperation, BACnetClient, BACnetNode, BACnetServer,
    BacnetProtocolError, EnableDisable, EngineeringUnits, EnrollmentSummaryEventStateFilter,
    ErrorClass, ErrorCode, EventState, EventType, LifeSafetyOperation, MessagePriority,
    ObjectIdentifier, ObjectType, Polarity, PropertyIdentifier, PropertyValue,
    ReinitializedState, Reliability, Segmentation, VTClass, enum_name,
)

PEER = ""  # a port this module holds: see setUpModule
AI1 = ObjectIdentifier(ObjectType.ANALOG_INPUT, 1)
DEVICE = ObjectIdentifier(ObjectType.DEVICE, 1)
P = PropertyIdentifier


def setUpModule() -> None:
    """Hold a port for ``PEER``, so that what is sent there reaches no one.

    Most calls here are refused as they are made, but the ones that are taken
    are sent. To a port number written here they could land on a socket of
    another test module, since a port taken with 0 can be any (#2930).
    """
    global PEER
    held = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    unittest.addModuleCleanup(held.close)
    held.bind(("127.0.0.1", 0))
    PEER = f"127.0.0.1:{held.getsockname()[1]}"


def server() -> BACnetServer:
    return BACnetServer.bip(9875, interface="127.0.0.1", port=0)


@contextlib.asynccontextmanager
async def running(server: BACnetServer):
    """``server`` started, and stopped at the end; gives its address."""
    await server.start()
    try:
        yield await server.local_address()
    finally:
        await server.stop()


def notification(**fields) -> dict:
    device = {"kind": "device", "object_identifier": DEVICE}
    return {"notifications": [{
        "source_device": device, "operation": AuditOperation.READ, "target_device": device,
        **fields,
    }]}


def query(**fields) -> dict:
    return {
        "audit_log": ObjectIdentifier(ObjectType.AUDIT_LOG, 1),
        "query_parameters": {"kind": "by_target", "target_device_identifier": DEVICE,
                             "successful_actions_only": 0, **fields},
        "requested_count": 1,
    }


def reporter(selector) -> list:
    return [{"instance": 1, "audit_level": "audit_all", "auditable_operations": 2,
             "issue_confirmed_notifications": False, "monitored_objects": [selector]}]


class MemberOnlyTests(unittest.IsolatedAsyncioTestCase):
    """Rule 2: only a member of the argument's own class."""

    def check(self, sites, refusal=TypeError) -> None:
        for name, cls, call in sites:
            member = next(iter(cls))
            number = int(member)
            # Both have the member's number, so only the class tells them apart.
            other = (EngineeringUnits if cls is not EngineeringUnits else ErrorCode)(number)
            # A caller's own enum of the same name, and an object that only says
            # it is a member: isinstance believes its __class__.
            own = enum.IntEnum(cls.__name__, {member.name: number})(number)
            faked = mock.MagicMock(spec=cls)
            self.assertIsInstance(faked, cls)
            for wrong in (number, other, ErrorCode(number), True, own, faked):
                # The message names the enum, so no other mistake passes for it.
                with self.subTest(site=name, wrong=repr(wrong)), \
                        self.assertRaisesRegex(refusal, cls.__name__):
                    made = call(wrong)
                    # The refusal comes with the call. One that was taken goes
                    # nowhere: its peer never answers.
                    if inspect.isawaitable(made):
                        made.cancel()

    async def test_client_arguments(self) -> None:
        async with BACnetClient.bip(interface="127.0.0.1", port=0,
                                    broadcast_address="127.0.0.1") as client:
            self.check([
                ("read_property", P, lambda v: client.read_property(PEER, AI1, v)),
                ("write_property", P,
                 lambda v: client.write_property(PEER, AI1, v, PropertyValue.null())),
                ("subscribe_cov_property", P,
                 lambda v: client.subscribe_cov_property(PEER, 1, AI1, v, False, 60)),
                ("read_range", P, lambda v: client.read_range(PEER, AI1, v)),
                ("add_list_element", P, lambda v: client.add_list_element(PEER, AI1, v, b"")),
                ("device_communication_control", EnableDisable,
                 lambda v: client.device_communication_control(PEER, v)),
                ("reinitialize_device", ReinitializedState,
                 lambda v: client.reinitialize_device(PEER, v)),
                ("acknowledgment_filter", AcknowledgmentFilter,
                 lambda v: client.get_enrollment_summary(PEER, v)),
                ("event_state_filter", EnrollmentSummaryEventStateFilter,
                 lambda v: client.get_enrollment_summary(PEER, event_state_filter=v)),
                ("event_type_filter", EventType,
                 lambda v: client.get_enrollment_summary(PEER, event_type_filter=v)),
                ("confirmed_text_message", MessagePriority,
                 lambda v: client.confirmed_text_message(PEER, DEVICE, v, "hello")),
                ("life_safety_operation", LifeSafetyOperation,
                 lambda v: client.life_safety_operation(PEER, 1, "operator", v)),
                ("vt_open", VTClass, lambda v: client.vt_open(PEER, v, 1)),
            ])

    async def test_items_of_a_client_list_or_dict(self) -> None:
        async with BACnetClient.bip(interface="127.0.0.1", port=0,
                                    broadcast_address="127.0.0.1") as client:
            self.check([
                ("read_property_multiple", P,
                 lambda v: client.read_property_multiple(PEER, [(AI1, [(v, None)])])),
                ("write_property_multiple", P,
                 lambda v: client.write_property_multiple(
                     PEER, [(AI1, [(v, PropertyValue.null(), None, None)])])),
                ("read_property_from_devices", P,
                 lambda v: client.read_property_from_devices([(1, AI1, v, None)])),
                ("subscribe_cov_property_multiple", P,
                 lambda v: client.subscribe_cov_property_multiple(
                     PEER, 1, [(AI1, [(v, None, None, False)])], False)),
                ("audit operation", AuditOperation,
                 lambda v: client.confirmed_audit_notification_typed(
                     PEER, notification(operation=v))),
                ("audit target_property", P,
                 lambda v: client.confirmed_audit_notification_typed(
                     PEER, notification(target_property={"property_identifier": v}))),
                ("audit query target_property_identifier", P,
                 lambda v: client.audit_log_query_typed(
                     PEER, query(target_property_identifier=v))),
            ])

    async def test_an_argument_with_other_forms(self) -> None:
        # Each takes another type beside its enum: text, or an object.
        async with running(server()) as address:
            async with BACnetClient.bip(interface="127.0.0.1", port=0,
                                        broadcast_address="127.0.0.1") as client:
                device = await client.device(address)
                self.check([
                    ("Device.read", P, lambda v: device.read("device:9875", v)),
                    ("Device.inventory types", ObjectType, lambda v: device.inventory(types=[v])),
                ])
                # create_object's own refusal, for anything it doesn't take.
                self.check([
                    ("create_object", ObjectType, lambda v: client.create_object(PEER, v)),
                ], ValueError)
        waiting = server()
        waiting.add_audit_reporter(1, "Reporter")
        self.check([
            ("monitored_objects", ObjectType,
             lambda v: waiting.configure_audit_reporters(reporter(v))),
        ])

    async def test_server_arguments_and_constructors(self) -> None:
        reference = {"object_identifier": AI1}
        self.check([
            ("ObjectIdentifier", ObjectType, lambda v: ObjectIdentifier(v, 1)),
            ("enum_name", P, lambda v: enum_name(v, 1)),
            ("BACnetServer segmentation_supported", Segmentation,
             lambda v: BACnetServer.bip(1, segmentation_supported=v)),
            ("BACnetNode segmentation_supported", Segmentation,
             lambda v: BACnetNode.bip(1, segmentation_supported=v)),
            ("server read_property", P, lambda v: server().read_property(AI1, v)),
            ("write_property_local", P,
             lambda v: server().write_property_local(
                 AI1, v, PropertyValue.null(), source_object=None)),
            ("set_reliability_local", Reliability,
             lambda v: server().set_reliability_local(AI1, v)),
            ("add_event_enrollment event_type", EventType,
             lambda v: server().add_event_enrollment(1, "EE", event_type=v)),
            ("a reference tuple", P,
             lambda v: server().add_trend_log(1, "TL", 10, reference=(AI1, v))),
            ("a reference mapping", P,
             lambda v: server().add_trend_log(
                 1, "TL", 10, reference={**reference, "property_identifier": v})),
        ])

    async def test_a_member_is_taken(self) -> None:
        """The refusals above come from the class, not from the call."""
        self.assertEqual(ObjectIdentifier(ObjectType.DEVICE, 1).object_type, ObjectType.DEVICE)
        self.assertEqual(ObjectIdentifier(ObjectType(200), 1).object_type, ObjectType(200))
        self.assertEqual(enum_name(P.EVENT_STATE, 3), "HIGH_LIMIT")
        waiting = server()
        waiting.add_trend_log(1, "TL", 10, reference=(AI1, P.PRESENT_VALUE))
        reporting = server()
        reporting.add_audit_reporter(1, "Reporter")
        reporting.configure_audit_reporters(reporter(ObjectType.ANALOG_VALUE))
        BACnetServer.bip(1, segmentation_supported=Segmentation.NO_SEGMENTATION)
        async with running(waiting) as address:
            async with BACnetClient.bip(interface="127.0.0.1", port=0,
                                        broadcast_address="127.0.0.1") as client:
                device = await client.device(address)
                read = await device.read("device:9875", P.OBJECT_TYPE)
                self.assertEqual(read.value.value, ObjectType.DEVICE)
                inventory = await device.inventory(types=[ObjectType.TREND_LOG])
                self.assertEqual([p.object_id.object_type for p in inventory],
                                 [ObjectType.TREND_LOG])


class OwnUnits(enum.IntEnum):
    """A caller's own enum: a rule 3 argument reads its members as ints."""

    C = 62


class FakedMember(int):
    """An int that says it is an ``ObjectType``, as a proxy of a member does."""

    @property
    def __class__(self):
        return ObjectType


UNITS_SITES = {
    "add_analog_input": lambda s, v: s.add_analog_input(1, "O", units=v),
    "add_analog_output": lambda s, v: s.add_analog_output(1, "O", units=v),
    "add_analog_value": lambda s, v: s.add_analog_value(1, "O", units=v),
    "add_accumulator": lambda s, v: s.add_accumulator(1, "O", units=v),
    "add_pulse_converter": lambda s, v: s.add_pulse_converter(1, "O", units=v),
    "add_staging": lambda s, v: s.add_staging(
        1, "O", 1.0, 0.0, v, 8, [(10.0, [True], 1.0), (20.0, [False], 1.0)],
        [ObjectIdentifier(ObjectType.BINARY_OUTPUT, 1)]),
    "add_loop output": lambda s, v: s.add_loop(1, "O", output_units=v),
    "add_loop controlled variable": lambda s, v: s.add_loop(1, "O", controlled_variable_units=v),
    "add_loop proportional": lambda s, v: s.add_loop(1, "O", proportional_constant_units=v),
    "add_loop integral": lambda s, v: s.add_loop(1, "O", integral_constant_units=v),
    "add_loop derivative": lambda s, v: s.add_loop(1, "O", derivative_constant_units=v),
}
POLARITY_SITES = {
    "add_binary_input": lambda s, v: s.add_binary_input(1, "O", polarity=v),
    "add_binary_output": lambda s, v: s.add_binary_output(1, "O", polarity=v),
}


class MemberOrIntTests(unittest.IsolatedAsyncioTestCase):
    """Rule 3: a member of the argument's class or an int, no other member."""

    def test_units(self) -> None:
        for site, add in UNITS_SITES.items():
            for wrong in (ObjectType.DEVICE, ErrorCode.UNKNOWN_OBJECT, Polarity.REVERSE,
                          PropertyIdentifier(62)):
                with self.subTest(site=site, wrong=repr(wrong)):
                    with self.assertRaisesRegex(
                        TypeError, f"expected EngineeringUnits or int, not {type(wrong).__name__}"
                    ):
                        add(server(), wrong)
            for right in (EngineeringUnits.DEGREES_CELSIUS, EngineeringUnits(1000), 62, OwnUnits.C):
                with self.subTest(site=site, right=repr(right)):
                    add(server(), right)
            with self.subTest(site=site, wrong="out of range"), self.assertRaises(OverflowError):
                add(server(), 2**32)

    async def test_polarity(self) -> None:
        for site, add in POLARITY_SITES.items():
            for wrong in (EventState.FAULT, ObjectType(0), ErrorClass.OBJECT):
                with self.subTest(site=site, wrong=repr(wrong)):
                    with self.assertRaisesRegex(TypeError, "expected Polarity or int, not"):
                        add(server(), wrong)
            for right in (Polarity.REVERSE, 1):
                with self.subTest(site=site, right=repr(right)):
                    add(server(), right)
        started = server()
        started.add_binary_input(1, "BI")
        bi = ObjectIdentifier(ObjectType.BINARY_INPUT, 1)
        async with running(started):
            with self.assertRaisesRegex(TypeError, "expected Polarity or int, not EventState"):
                await started.set_polarity_local(bi, EventState.FAULT)
            for right in (Polarity.REVERSE, 0):
                await started.set_polarity_local(bi, right)
            with self.assertRaises(BacnetProtocolError):
                await started.set_polarity_local(bi, Polarity(7))

    async def test_what_only_claims_another_enum(self) -> None:
        """Refused like a member of it, or a proxy of ``ObjectType.DEVICE`` would
        be unit 8. Rule 2 asks for the type instead: each errs on refusing."""
        async with BACnetClient.bip(interface="127.0.0.1", port=0,
                                    broadcast_address="127.0.0.1") as client:
            sites = {
                "units": lambda v: server().add_analog_value(1, "AV", units=v),
                "polarity": lambda v: server().add_binary_input(1, "BI", polarity=v),
                "error class": lambda v: client.confirmed_audit_notification_typed(
                    PEER, notification(result=(v, ErrorCode.OTHER))).cancel(),
                "error code": lambda v: client.confirmed_audit_notification_typed(
                    PEER, notification(result=(ErrorClass.OBJECT, v))).cancel(),
            }
            for site, call in sites.items():
                for wrong in (FakedMember(1), mock.MagicMock(spec=ObjectType)):
                    self.assertIsInstance(wrong, ObjectType)
                    with self.subTest(site=site, wrong=type(wrong).__name__):
                        with self.assertRaises(TypeError):
                            call(wrong)

    async def test_an_audit_result(self) -> None:
        async with BACnetClient.bip(interface="127.0.0.1", port=0,
                                    broadcast_address="127.0.0.1") as client:
            def send(result):
                return client.confirmed_audit_notification_typed(
                    PEER, notification(result=result))
            for index, wrong in [
                (0, (ErrorCode.OTHER, ErrorCode.OTHER)),
                (0, (ObjectType.DEVICE, 0)),
                (1, (ErrorClass.OBJECT, ErrorClass.OBJECT)),
                (1, (1, ObjectType.DEVICE)),
            ]:
                with self.subTest(wrong=wrong):
                    with self.assertRaisesRegex(TypeError, rf"result\[{index}\]"):
                        send(wrong).cancel()
            for right in [(ErrorClass.OBJECT, ErrorCode.UNKNOWN_OBJECT), (1, 31)]:
                with self.subTest(right=right):
                    send(right).cancel()


class PlainNumberTests(unittest.IsolatedAsyncioTestCase):
    """Rule 4: a number is any int, so a member counts as its number."""

    def test_a_member_is_its_number(self) -> None:
        self.assertEqual(ObjectIdentifier(ObjectType.DEVICE, ObjectType.DEVICE).instance, 8)
        self.assertEqual(PropertyValue.enumerated(EventState.HIGH_LIMIT),
                         PropertyValue.enumerated(3))
        self.assertEqual(1 << AuditOperation.WRITE, 2)
        server().add_analog_value(1, "AV", auditable_operations=1 << AuditOperation.WRITE)

    async def test_a_member_as_a_value_to_write(self) -> None:
        """The number is written, whatever the member's class."""
        writing = server()
        writing.add_analog_value(1, "AV", units=OwnUnits.C)
        async with running(writing) as address:
            async with BACnetClient.bip(interface="127.0.0.1", port=0,
                                        broadcast_address="127.0.0.1") as client:
                device = await client.device(address)
                read = await device.read("av:1", P.UNITS)
                self.assertEqual(read.value.value, EngineeringUnits.DEGREES_CELSIUS)
                preview = await device.preview_write("av:1", "units", EngineeringUnits.VOLTS)
                self.assertEqual(preview.value.value.value, EngineeringUnits.VOLTS)
                by_text = await device.preview_write("av:1", "units", "volts")
                self.assertEqual(preview.value.text, by_text.value.text)
                # The design lead is asked whether a member of a class that the
                # property doesn't take should be refused here (#2930). Today it
                # is its number: DEVICE (8) is volt-amperes.
                other = await device.preview_write("av:1", "units", ObjectType.DEVICE)
                self.assertEqual(other.value.value.value, EngineeringUnits.VOLT_AMPERES)
                self.assertEqual(other.value.text, "volt-amperes")


class AuditMaskTests(unittest.IsolatedAsyncioTestCase):
    """An audit operation mask takes ``1 << member``, not the member itself."""

    async def test_a_lone_operation_is_no_mask(self) -> None:
        AV1 = ObjectIdentifier(ObjectType.ANALOG_VALUE, 1)
        recipient = {"kind": "device", "object_identifier": DEVICE}

        def node():
            return BACnetNode.bip(
                2, interface="127.0.0.1", port=0, mutation_policy="deny_all",
                audit_recipient=recipient,
                source_audit_reporter=ObjectIdentifier(ObjectType.AUDIT_REPORTER, 1))

        def reporters(v):
            reporting = server()
            reporting.add_audit_reporter(1, "R")
            return reporting.configure_audit_reporters(
                [{**reporter(AV1)[0], "auditable_operations": v}])

        async with BACnetClient.bip(interface="127.0.0.1", port=0,
                                    broadcast_address="127.0.0.1") as client:
            sites = {
                "add_analog_value": lambda v: server().add_analog_value(
                    1, "AV", auditable_operations=v),
                "add_binary_value": lambda v: server().add_binary_value(
                    1, "BV", auditable_operations=v),
                "configure_audit_recipient": lambda v: server().configure_audit_recipient(
                    recipient, auditable_operations=v),
                "configure_audit_reporters": reporters,
                "a node's add_audit_reporter": lambda v: node().server.add_audit_reporter(
                    1, "R", audit_level="audit_all", auditable_operations=v),
                "audit_log_query_typed by target": lambda v: client.audit_log_query_typed(
                    PEER, query(operations=v)),
                "audit_log_query_typed by source": lambda v: client.audit_log_query_typed(
                    PEER, {**query(), "query_parameters": {
                        "kind": "by_source", "source_device_identifier": DEVICE,
                        "successful_actions_only": 0, "operations": v}}),
            }
            for site, call in sites.items():
                for operation in (AuditOperation.READ, AuditOperation.WRITE, AuditOperation(40)):
                    with self.subTest(site=site, wrong=repr(operation)):
                        with self.assertRaises(TypeError) as refused:
                            made = call(operation)
                            if inspect.isawaitable(made):
                                made.cancel()
                        self.assertRegex(str(refused.exception), "operations is a bit mask")
                        self.assertTrue(str(refused.exception).endswith(f"1 << {operation!r}"))
                for right in (1 << AuditOperation.WRITE, 2):
                    with self.subTest(site=site, right=right):
                        made = call(right)
                        if inspect.isawaitable(made):
                            made.cancel()


if __name__ == "__main__":
    unittest.main()
