"""The claimed Protocol_Revision (#2846, #2847): ``protocol_revision`` on
``BACnetServer`` and the endpoints is 22 unless given, 23 or 24. A value off
that ladder is refused at the constructor, an object or property a later
revision added at its ``add_*`` call, and the Device's Protocol_Revision and
Protocol_Object_Types_Supported follow the claim on the wire."""
import tempfile
import unittest
from pathlib import Path

from rusty_bacnet import (BACnetClient, BacnetProtocolError, BACnetServer, BipEndpoint, ErrorCode,
                          MstpEndpoint, ObjectIdentifier, ObjectType, PropertyIdentifier,
                          ScEndpoint)

P = PropertyIdentifier
DEVICE = 2_846_001
COLOR = ObjectIdentifier(ObjectType.COLOR, 1)
LADDER = "22 23 24"

SC = {
    "sc_hub": "wss://localhost:1",
    "sc_vmac": b"\x02\x00\x00\x00\x00\x01",
    "sc_ca_cert": "absent-ca.pem",
    "sc_client_cert": "absent-cert.pem",
    "sc_client_key": "absent-key.pem",
}
UUID = bytes.fromhex("8e62ac46d7084226913776a32b619315")

CONSTRUCTORS = {
    "BACnetServer": lambda **claim: BACnetServer(
        DEVICE, interface="127.0.0.1", port=0, broadcast_address="127.0.0.1", **claim),
    "BipEndpoint": lambda **claim: BipEndpoint(
        DEVICE, interface="127.0.0.1", port=0, broadcast_address="127.0.0.1", **claim),
    "MstpEndpoint": lambda **claim: MstpEndpoint(
        DEVICE, serial_port="/tmp/nonexistent", **claim),
    "ScEndpoint": lambda **claim: ScEndpoint(DEVICE, sc_device_uuid=UUID, **SC, **claim),
    "BACnetServer on SC": lambda **claim: BACnetServer(
        DEVICE, transport="sc", sc_device_uuid=UUID, **SC, **claim),
}
ON_SC = ("ScEndpoint", "BACnetServer on SC")


class ClaimKeywordTests(unittest.TestCase):
    def test_the_claim_is_22_unless_given_and_reads_back(self):
        for name, build in CONSTRUCTORS.items():
            with self.subTest(name):
                self.assertEqual(build().protocol_revision, 22)
                self.assertEqual(build(protocol_revision=23).protocol_revision, 23)
                if name not in ON_SC:
                    self.assertEqual(build(protocol_revision=24).protocol_revision, 24)

    def test_a_value_off_the_ladder_is_refused_naming_the_ladder(self):
        for name, build in CONSTRUCTORS.items():
            for off in (0, 1, 21, 25, 30):
                with self.subTest(name, protocol_revision=off):
                    with self.assertRaises(ValueError) as raised:
                        build(protocol_revision=off)
                    text = str(raised.exception)
                    self.assertIn(f"protocol revision {off} ", text)
                    self.assertIn(LADDER, text)

    def test_a_value_no_revision_could_be_is_a_value_error_too(self):
        for name, build in CONSTRUCTORS.items():
            for off in (-1, 65536, 70000, 2**80):
                with self.subTest(name, protocol_revision=off):
                    with self.assertRaises(ValueError) as raised:
                        build(protocol_revision=off)
                    text = str(raised.exception)
                    self.assertIn(f"protocol revision {off} ", text)
                    self.assertIn(LADDER, text)
            for wrong in ("22", 22.0, None):
                with self.subTest(name, protocol_revision=wrong), self.assertRaises(TypeError):
                    build(protocol_revision=wrong)

    def test_the_keyword_is_keyword_only(self):
        import inspect
        for cls in (BACnetServer, BipEndpoint, MstpEndpoint, ScEndpoint):
            with self.subTest(cls.__name__):
                parameters = inspect.signature(cls).parameters
                self.assertIs(parameters["protocol_revision"].kind,
                              inspect.Parameter.KEYWORD_ONLY)
                # The signature help() prints states the default itself.
                self.assertEqual(parameters["protocol_revision"].default, 22)
                self.assertIn("protocol_revision=22", cls.__text_signature__)
                # As many positional arguments as the constructor has
                # parameters reaches past the last positional one, so the
                # call is refused for its count before any value is read.
                with self.assertRaises(TypeError) as raised:
                    cls(*([DEVICE] * len(parameters)))
                self.assertIn("positional", str(raised.exception))

    def test_a_secure_connect_device_stops_at_23(self):
        for name in ON_SC:
            with self.subTest(name), self.assertRaises(ValueError) as raised:
                CONSTRUCTORS[name](protocol_revision=24)
            text = str(raised.exception)
            self.assertIn("BACnet/SC", text)
            self.assertIn("claim 23", text)


class NewerThanTheClaimTests(unittest.TestCase):
    """What revision 24 added, on servers claiming less and claiming it."""

    def builders(self):
        color = ObjectIdentifier(ObjectType.COLOR, 4_194_303)
        return {
            "add_color": ("COLOR", lambda s: s.add_color(1, "C")),
            "add_color_temperature": (
                "COLOR_TEMPERATURE", lambda s: s.add_color_temperature(1, "CT")),
            "high_end_trim": ("HIGH_END_TRIM",
                              lambda s: s.add_lighting_output(1, "LO", high_end_trim=90.0)),
            "low_end_trim": ("LOW_END_TRIM",
                             lambda s: s.add_lighting_output(1, "LO", low_end_trim=10.0)),
            "color_reference": ("COLOR_REFERENCE",
                                lambda s: s.add_lighting_output(1, "LO", color_reference=color)),
            "binary color_reference": (
                "COLOR_REFERENCE",
                lambda s: s.add_binary_lighting_output(1, "BLO", color_reference=color)),
            "write_every_scheduled_action": (
                "WRITE_EVERY_SCHEDULED_ACTION",
                lambda s: s.add_schedule(1, "S", write_every_scheduled_action=True)),
        }

    def test_each_is_refused_below_24_naming_24_and_keeps_nothing(self):
        for claim in ({}, {"protocol_revision": 22}, {"protocol_revision": 23}):
            claimed = claim.get("protocol_revision", 22)
            for name, (subject, add) in self.builders().items():
                with self.subTest(name, claimed=claimed):
                    server = CONSTRUCTORS["BACnetServer"](**claim)
                    with self.assertRaises(ValueError) as raised:
                        add(server)
                    text = str(raised.exception)
                    self.assertIn(subject, text)
                    self.assertIn("needs a claimed protocol revision of 24", text)
                    self.assertIn(f"the device claims {claimed}", text)
                    self.assertEqual(server._pending_registration_count(), 0)

    def test_a_claim_of_24_takes_each(self):
        for name, (_, add) in self.builders().items():
            with self.subTest(name):
                server = CONSTRUCTORS["BACnetServer"](protocol_revision=24)
                add(server)
                self.assertEqual(server._pending_registration_count(), 1)

    def test_plain_lighting_outputs_fit_the_default_claim(self):
        server = CONSTRUCTORS["BACnetServer"]()
        server.add_lighting_output(1, "LO")
        server.add_binary_lighting_output(1, "BLO")
        server.add_schedule(1, "S", write_every_scheduled_action=False)
        self.assertEqual(server._pending_registration_count(), 3)

    def test_a_refused_color_object_opens_no_file(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "color.bin"
            server = CONSTRUCTORS["BACnetServer"]()
            with self.assertRaises(ValueError):
                server.add_color(1, "C", default_color=(0.0, 0.0), storage_path=str(path))
            with self.assertRaises(ValueError):
                server.add_color_temperature(1, "CT", storage_path=str(path))
            self.assertFalse(path.exists())


class ClaimOnTheWireTests(unittest.IsolatedAsyncioTestCase):
    async def read_claim(self, address):
        device = ObjectIdentifier(ObjectType.DEVICE, DEVICE)
        async with BACnetClient(interface="127.0.0.1", port=0, broadcast_address="127.0.0.1",
                                apdu_timeout_ms=2000) as client:
            revision = await client.read_property(address, device, P.PROTOCOL_REVISION)
            types = await client.read_property(
                address, device, P.PROTOCOL_OBJECT_TYPES_SUPPORTED)
            services = await client.read_property(
                address, device, P.PROTOCOL_SERVICES_SUPPORTED)
        self.assertEqual(revision.tag, "unsigned")
        self.assertEqual(types.tag, "bit_string")
        self.assertEqual(services.tag, "bit_string")
        return revision.value, types.value, services.value

    async def test_a_server_states_its_claim_and_a_string_of_that_length(self):
        for claim, expected, length in (({}, 22, 63), ({"protocol_revision": 23}, 23, 63),
                                        ({"protocol_revision": 24}, 24, 65)):
            with self.subTest(expected):
                server = CONSTRUCTORS["BACnetServer"](**claim)
                if expected == 24:
                    server.add_color(1, "C")
                await server.start()
                try:
                    revision, types, services = await self.read_claim(
                        await server.local_address())
                    local = await server.read_property(
                        ObjectIdentifier(ObjectType.DEVICE, DEVICE), P.PROTOCOL_REVISION)
                finally:
                    await server.stop()
                self.assertEqual(revision, expected)
                self.assertEqual(local.value, expected)
                self.assertEqual(len(types), length)
                self.assertEqual(len(services), 49)
                bits = types.bits
                self.assertTrue(bits[ObjectType.DEVICE.to_raw()])
                if length == 65:
                    self.assertTrue(bits[ObjectType.COLOR.to_raw()])
                    self.assertTrue(bits[ObjectType.COLOR_TEMPERATURE.to_raw()])

    async def test_write_every_scheduled_action_is_served_from_24(self):
        """#2853: FALSE unless set, served from a claim of 24 and absent
        below it, read over the wire."""
        for claimed in (22, 24):
            with self.subTest(claimed=claimed):
                server = CONSTRUCTORS["BACnetServer"](protocol_revision=claimed)
                server.add_schedule(1, "Plain")
                if claimed == 24:
                    server.add_schedule(2, "Every", write_every_scheduled_action=True)
                await server.start()
                try:
                    address = await server.local_address()
                    async with BACnetClient(interface="127.0.0.1", port=0,
                                            broadcast_address="127.0.0.1",
                                            apdu_timeout_ms=2000) as client:
                        plain = ObjectIdentifier(ObjectType.SCHEDULE, 1)
                        if claimed == 24:
                            every = ObjectIdentifier(ObjectType.SCHEDULE, 2)
                            read = [await client.read_property(
                                address, oid, P.WRITE_EVERY_SCHEDULED_ACTION)
                                for oid in (plain, every)]
                            self.assertEqual([(value.tag, value.value) for value in read],
                                             [("boolean", False), ("boolean", True)])
                        else:
                            with self.assertRaises(BacnetProtocolError) as raised:
                                await client.read_property(
                                    address, plain, P.WRITE_EVERY_SCHEDULED_ACTION)
                            self.assertEqual(raised.exception.error_code,
                                             ErrorCode.UNKNOWN_PROPERTY.to_raw())
                finally:
                    await server.stop()

    async def test_an_endpoint_and_its_server_state_the_endpoints_claim(self):
        for claim, expected, length in (({}, 22, 63), ({"protocol_revision": 24}, 24, 65)):
            with self.subTest(expected):
                async with CONSTRUCTORS["BipEndpoint"](**claim) as endpoint:
                    self.assertEqual(endpoint.protocol_revision, expected)
                    server = await endpoint.server()
                    self.assertEqual(server.protocol_revision, expected)
                    revision, types, _ = await self.read_claim(
                        await endpoint.local_address())
                self.assertEqual(revision, expected)
                self.assertEqual(len(types), length)


if __name__ == "__main__":
    unittest.main()
