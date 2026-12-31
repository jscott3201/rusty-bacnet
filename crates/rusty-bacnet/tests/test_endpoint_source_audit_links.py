"""The source Audit Reporter keywords on BACnet/SC and MS/TP nodes (#2357):
each binding address and address recipient in its link's format, refused at
construction by that link's rules, and an SC node's records arriving at an
SC server's Audit Log. MS/TP records, and routed bindings ("network:0xMAC" on
every link, #2371), are checked on the wire in Rust (bacnet-endpoint's
source_link_tests.rs and source_routed_tests.rs): an MS/TP node needs a
serial port here."""
import asyncio
import tempfile
import unittest
from pathlib import Path

from rusty_bacnet import (AuditOperation, BACnetClient, BACnetNode, BACnetServer,
                          ObjectIdentifier, ObjectType, PropertyIdentifier,
                          ReinitializedState, RoutedTarget, ScHub)

from openssl_fixture import require_openssl, site_authority

O = ObjectType
REPORTER = ObjectIdentifier(O.AUDIT_REPORTER, 1)
LOGGER = ObjectIdentifier(O.DEVICE, 999)
RESET = 1 << 8
SC_UUID = bytes.fromhex("8e62ac46d7084226913776a32b619315")
HUB_UUID = bytes.fromhex("9a21f1641a15454d9ed7e3a2710d7001")
SC_VMAC = b"\x02\x00\x00\x00\x00\x0a"
HUB_VMAC = b"\x02\x00\x00\x00\x00\x01"


def source(**overrides):
    keywords = {
        "on_reinitialize": lambda request: None,
        "mutation_policy": "read_only",
        "source_audit_reporter": REPORTER,
        "audit_recipient": {"kind": "device", "object_identifier": LOGGER},
    }
    keywords.update(overrides)
    return keywords


def sc_node(hub="wss://localhost:1", ca="absent-ca.pem", cert="absent.pem",
            key="absent.key", **overrides):
    return BACnetNode.sc(2357, hub=hub, vmac=SC_VMAC, ca_cert=ca, client_cert=cert,
                         client_key=key, device_uuid=SC_UUID, **source(**overrides))


def mstp_node(**overrides):
    return BACnetNode.mstp(2357, serial_port="/tmp/nonexistent", mac=3, **source(**overrides))


class LinkBindingTests(unittest.TestCase):
    def test_each_link_takes_its_own_address_format(self):
        for make, good in ((sc_node, ["02:00:00:00:00:0b", "02000000000b"]),
                           (mstp_node, ["7", "0", "254"])):
            for address in good:
                with self.subTest(make=make.__name__, address=address):
                    owner = make(audit_device_bindings=[(LOGGER, address)])
                    owner.server.add_audit_reporter(1, "Source", audit_level="audit_all",
                                                    auditable_operations=RESET)
                    self.assertEqual(owner.server._pending_registration_count(), 1)

    def test_each_link_refuses_what_cant_be_a_unicast_recipient_there(self):
        device = ObjectIdentifier(O.DEVICE, 7)
        cases = {
            sc_node: ["ff:ff:ff:ff:ff:ff", "00:00:00:00:00:00", "02:00:00:00:00:0a",
                      "02:00:00:00:0b", "127.0.0.1:47808", "7", "zz:00:00:00:00:0b"],
            mstp_node: ["255", "3", "256", "-1", "02:00:00:00:00:0b",
                        "127.0.0.1:47808", "seven"],
        }
        for make, refused in cases.items():
            for address in refused:
                with self.subTest(make=make.__name__, address=address):
                    with self.assertRaisesRegex(ValueError, r"audit_device_bindings\[0\]"):
                        make(audit_device_bindings=[(device, address)])

    def test_the_other_keywords_are_refused_as_on_bip(self):
        for make in (sc_node, mstp_node):
            refused = [
                {"source_audit_reporter": ObjectIdentifier(O.ANALOG_VALUE, 1)},
                {"mutation_policy": "permissive"},
                {"audit_recipient": None},
                {"audit_device_bindings": [(LOGGER, "7"), (LOGGER, "8")]},
                {"source_audit_reporter": None, "audit_device_bindings": [(LOGGER, "7")]},
            ]
            for overrides in refused:
                with self.subTest(make=make.__name__, overrides=overrides):
                    with self.assertRaises(ValueError):
                        make(**overrides)

    def test_each_link_parses_only_its_own_exact_format(self):
        cases = {
            sc_node: ["::02000000000b::", "0:2:0:0:0:0:0:0:0:0:0:b", "02-00-00-00-00-0b",
                          "020:00:00:00:00:b", "02:00:00:00:00:0b ", " 02000000000b",
                          "02:00:00:00:00:0b:", "02000000000", "0x02000000000b"],
            mstp_node: ["+7", "-0", " 7", "7 ", "", "7.0", "0x7", "\u0663"],
        }
        for make, refused in cases.items():
            for address in refused:
                with self.subTest(make=make.__name__, address=address):
                    with self.assertRaisesRegex(ValueError, r"audit_device_bindings\[0\] address"):
                        make(audit_device_bindings=[(LOGGER, address)])

    def test_an_address_recipient_follows_the_links_rule(self):
        def address(mac, network=0):
            return {"kind": "address", "network_number": network, "mac_address": mac}
        accepted = {
            sc_node: [address(b"\x02\x00\x00\x00\x00\x0b"),
                          address(b"\x02\x00\x00\x00\x00\x0b", network=5)],
            mstp_node: [address(b"\x07"), address(b"\x00"), address(b"\x07", network=5)],
        }
        for make, recipients in accepted.items():
            for recipient in recipients:
                with self.subTest(make=make.__name__, recipient=recipient):
                    owner = make(audit_recipient=recipient)
                    owner.server.add_audit_reporter(1, "Source", audit_level="audit_all",
                                                    auditable_operations=RESET)
                    self.assertEqual(owner.server._pending_registration_count(), 1)
        refused = {
            # Broadcast, all-zero, own, of another length, empty, global.
            sc_node: [address(b"\xff" * 6), address(b"\x00" * 6), address(SC_VMAC),
                          address(b"\x07"), address(b""),
                          address(b"\x02\x00\x00\x00\x00\x0b", network=65535)],
            mstp_node: [address(b"\xff"), address(b"\x03"), address(SC_VMAC), address(b""),
                            address(b"\x07", network=65535)],
        }
        for make, recipients in refused.items():
            for recipient in recipients:
                with self.subTest(make=make.__name__, recipient=recipient):
                    with self.assertRaisesRegex(ValueError, "audit_recipient"):
                        make(audit_recipient=recipient)

    def test_add_audit_reporter_needs_its_level_and_operations(self):
        for make in (sc_node, mstp_node):
            owner = make()
            with self.subTest(make=make.__name__):
                with self.assertRaisesRegex(ValueError, "audit_level and auditable_operations"):
                    owner.server.add_audit_reporter(1, "Source")
                with self.assertRaises(ValueError):
                    owner.server.add_audit_reporter(1, "Source", audit_level="sometimes",
                                                    auditable_operations=RESET)
                self.assertEqual(owner.server._pending_registration_count(), 0)


def bip_node(**overrides):
    return BACnetNode.bip(2357, interface="127.0.0.1", port=0,
                          broadcast_address="127.255.255.255", **source(**overrides))


class RoutedBindingTests(unittest.IsolatedAsyncioTestCase):
    """A Device behind a router, written "network:0xMAC" as the CLI writes a
    routed target, binds on every link (#2371)."""

    MAKERS = (bip_node, sc_node, mstp_node)

    def test_every_link_takes_a_routed_station(self):
        # The MAC is in the remote network's format: any length to 18 octets.
        for make in self.MAKERS:
            for address in ("2:0x05", "65534:0X0A000001BAC0", "1:0x" + "ab" * 18):
                with self.subTest(make=make.__name__, address=address):
                    owner = make(audit_device_bindings=[(LOGGER, address)])
                    owner.server.add_audit_reporter(1, "Source", audit_level="audit_all",
                                                    auditable_operations=RESET)
                    self.assertEqual(owner.server._pending_registration_count(), 1)

    def test_a_routed_binding_names_one_station_on_another_network(self):
        # Network 0 is an address's name for this network and 65535 every
        # network; an empty MAC is the network's broadcast.
        refused = ("0:0x05", "65535:0x05", "65536:0x05", "2:0x", "2:0x5", "2:0xzz",
                   "2:0x" + "ab" * 19, "+2:0x05", " 2:0x05", "2:0x05 ", "-2:0x05",
                   "2:05")
        for make in self.MAKERS:
            for address in refused:
                with self.subTest(make=make.__name__, address=address):
                    with self.assertRaisesRegex(ValueError, r"audit_device_bindings\[0\]"):
                        make(audit_device_bindings=[(LOGGER, address)])
            with self.subTest(make=make.__name__, repeated=True):
                with self.assertRaisesRegex(ValueError, "repeats a Device"):
                    make(audit_device_bindings=[(LOGGER, "2:0x05"), (LOGGER, "3:0x05")])

    def test_a_routed_target_binds_and_carries_the_one_station_mark(self):
        # A RoutedTarget with no router is a routed binding, the form that can
        # mark its address one station (#2738); the session learns the router.
        for make in self.MAKERS:
            for target in (RoutedTarget(2, b"\x05"), RoutedTarget(2, b"\xff", one_station=True),
                           RoutedTarget(2, b"\x00\x05", one_station=True)):
                with self.subTest(make=make.__name__, target=target):
                    owner = make(audit_device_bindings=[(LOGGER, target)])
                    owner.server.add_audit_reporter(1, "Source", audit_level="audit_all",
                                                    auditable_operations=RESET)
                    self.assertEqual(owner.server._pending_registration_count(), 1)
            with self.subTest(make=make.__name__, router=True), \
                    self.assertRaisesRegex(ValueError, r"audit_device_bindings\[0\].*router"):
                make(audit_device_bindings=[(LOGGER, RoutedTarget(2, b"\x05", router=b"\x0a"))])
            with self.subTest(make=make.__name__, wrong_type=True), \
                    self.assertRaisesRegex(TypeError, "a str or a RoutedTarget, not int"):
                make(audit_device_bindings=[(LOGGER, 5)])
            with self.subTest(make=make.__name__, repeated=True), \
                    self.assertRaisesRegex(ValueError, "repeats a Device"):
                make(audit_device_bindings=[(LOGGER, "2:0x05"), (LOGGER, RoutedTarget(3, b"\x05"))])

    async def test_a_confirmed_reporter_reaches_a_device_bound_marked_one_station(self):
        """A confirmed Reporter bound to a Device at 5:0xFF has no route to it
        (CONFIGURATION_ERROR) unless the binding is marked one station
        (#2738), when it reads NO_FAULT_DETECTED."""
        client = BACnetClient(interface="127.0.0.1", port=0, apdu_timeout_ms=2000)
        await client.__aenter__()
        try:
            for binding, reliability in (("5:0xff", 10), (RoutedTarget(5, b"\xff"), 10),
                                         (RoutedTarget(5, b"\xff", one_station=True), 0),
                                         ("5:0xff:one-station", 0),
                                         (RoutedTarget(5, b"\xff\xff", one_station=True), 10)):
                with self.subTest(binding=binding):
                    owner = bip_node(audit_device_bindings=[(LOGGER, binding)])
                    owner.server.add_audit_reporter(1, "Source", audit_level="audit_all",
                                                    auditable_operations=RESET,
                                                    issue_confirmed_notifications=True)
                    async with owner:
                        read = await client.read_property(
                            await owner.local_address(), REPORTER,
                            PropertyIdentifier.RELIABILITY)
                        self.assertEqual(read.value, reliability)
        finally:
            await client.stop()

    async def test_the_one_station_suffix_is_read_where_it_lifts_something(self):
        """The text form takes ``:one-station`` at the MACs the mark lifts
        (#2738), and refuses it anywhere else, as the CLI's grammar does."""
        for binding in ("5:0xFF:one-station", "9:0x0012:one-station"):
            with self.subTest(binding=binding):
                bip_node(audit_device_bindings=[(LOGGER, binding)])
        for binding in ("5:0x05:one-station", "5:0x0000:one-station", "5:0xFFFF:one-station",
                        "5:0xFF:One-Station", "5:0xFF:", "5:0xFF:arcnet"):
            with self.subTest(binding=binding):
                with self.assertRaises(ValueError):
                    bip_node(audit_device_bindings=[(LOGGER, binding)])

    async def test_a_routed_binding_resolves_in_a_running_session(self):
        """The Reporter of a B/IP node bound to a Device behind a router
        reads NO_FAULT_DETECTED: its recipient has a route."""
        owner = bip_node(audit_device_bindings=[(LOGGER, "5:0x7f000001bac0")])
        owner.server.add_audit_reporter(1, "Source", audit_level="audit_all",
                                        auditable_operations=RESET)
        client = BACnetClient(interface="127.0.0.1", port=0, apdu_timeout_ms=2000)
        await client.__aenter__()
        try:
            async with owner:
                reliability = await client.read_property(
                    await owner.local_address(), REPORTER, PropertyIdentifier.RELIABILITY)
                self.assertEqual(reliability.value, 0)  # NO_FAULT_DETECTED
        finally:
            await client.stop()


class ScSessionTests(unittest.IsolatedAsyncioTestCase):
    """The keywords reach a running SC session through a hub."""

    @classmethod
    def setUpClass(cls):
        require_openssl()
        cls.temp = tempfile.TemporaryDirectory(prefix="bacnet-source-links-")
        cls.addClassCleanup(cls.temp.cleanup)
        cls.root = Path(cls.temp.name)
        site_authority().provide(cls.root, "hub", "node", "sink", "client")

    def path(self, name):
        return str(self.root / name)

    async def stop(self, owner):
        await asyncio.wait_for(owner.stop(), 5)

    async def test_an_sc_session_selects_the_reporter_at_start(self):
        hub = ScHub(listen="127.0.0.1:0", cert=self.path("hub.pem"), key=self.path("hub.key"),
                    vmac=HUB_VMAC, ca_cert=self.path("site.pem"), device_uuid=HUB_UUID)
        await asyncio.wait_for(hub.start(), 10)
        try:
            url = await hub.url()

            def owner():
                return sc_node(url, self.path("site.pem"), self.path("node.pem"),
                               self.path("node.key"),
                               audit_device_bindings=[(LOGGER, "02:00:00:00:00:0b")])

            # The start checks that the Reporter was added.
            missing = owner()
            with self.assertRaisesRegex(ValueError, "was not added"):
                await asyncio.wait_for(missing.start(), 15)
            await missing.close()
            # Added, the session starts with it, and a local reset is reported.
            added = owner()
            added.server.add_audit_reporter(1, "Source", audit_level="audit_all",
                                            auditable_operations=RESET)
            await asyncio.wait_for(added.start(), 15)
            try:
                self.assertIsNone(await added.server.report_device_reset_local())
            finally:
                await asyncio.wait_for(added.close(), 5)
        finally:
            await asyncio.wait_for(hub.stop(), 5)


    async def test_an_sc_nodes_records_reach_an_sc_audit_log(self):
        """A peer's reset and a local reset, sent to an SC server's Audit
        Log, once to a bound Device recipient and once to an address one."""
        sink_device = ObjectIdentifier(O.DEVICE, 2358)
        sink_vmac = b"\x02\x00\x00\x00\x00\x0c"
        hub = ScHub(listen="127.0.0.1:0", cert=self.path("hub.pem"), key=self.path("hub.key"),
                    vmac=HUB_VMAC, ca_cert=self.path("site.pem"), device_uuid=HUB_UUID)
        await asyncio.wait_for(hub.start(), 10)
        self.addAsyncCleanup(self.stop, hub)
        url = await hub.url()
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        sink = BACnetServer(2358, transport="sc", sc_hub=url, sc_vmac=sink_vmac,
                            sc_device_uuid=bytes.fromhex("5c1d2e3f40514263748596a7b8c9dae0"),
                            sc_ca_cert=self.path("site.pem"),
                            sc_client_cert=self.path("sink.pem"),
                            sc_client_key=self.path("sink.key"))
        sink.add_audit_log(1, "sink", str(Path(directory.name) / "audit"), buffer_size=32)
        sink.configure_audit_notification_sink(1, policy="allow_all")
        await asyncio.wait_for(sink.start(), 10)
        self.addAsyncCleanup(self.stop, sink)
        client = BACnetClient(transport="sc", sc_hub=url, sc_vmac=b"\x02\x00\x00\x00\x00\x0d",
                              sc_device_uuid=bytes.fromhex("6d2e3f40516273849506a7b8c9daebf1"),
                              sc_ca_cert=self.path("site.pem"),
                              sc_client_cert=self.path("client.pem"),
                              sc_client_key=self.path("client.key"), apdu_timeout_ms=2000)
        await asyncio.wait_for(client.__aenter__(), 10)
        self.addAsyncCleanup(self.stop, client)

        async def records():
            query = {"audit_log": ObjectIdentifier(O.AUDIT_LOG, 1),
                     "query_parameters": {
                         "kind": "by_target", "successful_actions_only": 0,
                         "target_device_identifier": ObjectIdentifier(O.DEVICE, 2357)},
                     "requested_count": 32}
            result = await client.audit_log_query_typed("02:00:00:00:00:0c", query)
            return [entry["record"]["datum"]["audit_notification"]
                    for entry in result["records"]]

        cases = (
            ("device", {"kind": "device", "object_identifier": sink_device},
             [(sink_device, "02:00:00:00:00:0c")], b"\x02\x00\x00\x00\x00\x0e"),
            ("address", {"kind": "address", "network_number": 0, "mac_address": sink_vmac},
             None, b"\x02\x00\x00\x00\x00\x0f"),
        )
        this_device = {"kind": "device", "object_identifier": ObjectIdentifier(O.DEVICE, 2357)}
        for kind, recipient, bindings, vmac in cases:
            with self.subTest(recipient=kind):
                before = len(await records())
                owner = BACnetNode.sc(2357, hub=url, vmac=vmac, ca_cert=self.path("site.pem"),
                                      client_cert=self.path("node.pem"), client_key=self.path("node.key"),
                                      device_uuid=bytes([vmac[-1]]) + SC_UUID[1:],
                                      **source(audit_recipient=recipient,
                                               audit_device_bindings=bindings))
                owner.server.add_audit_reporter(1, "Source", audit_level="audit_all",
                                                auditable_operations=RESET)
                await asyncio.wait_for(owner.start(), 15)
                try:
                    address = await owner.local_address()
                    await client.reinitialize_device(address, ReinitializedState.WARMSTART)
                    self.assertIsNone(await owner.server.report_device_reset_local())
                    async with asyncio.timeout(10):
                        while len(found := await records()) < before + 2:
                            await asyncio.sleep(0.05)
                finally:
                    await asyncio.wait_for(owner.close(), 5)
                # The two newest records are the local reset and the peer's,
                # which names the peer and its invoke ID. They are separate
                # sends, so either can reach the sink first: tell them apart
                # by the invoke ID, not by position.
                newest = found[:2]
                local = next(r for r in newest if r["invoke_id"] is None)
                peer = next(r for r in newest if r["invoke_id"] is not None)
                for record in (local, peer):
                    self.assertEqual(record["operation"], AuditOperation.DEVICE_RESET)
                    self.assertEqual(record["target_device"], this_device)
                self.assertEqual(local["source_device"], this_device)
                self.assertIsNone(local["invoke_id"])
                self.assertEqual(peer["source_device"],
                                 {"kind": "address", "network_number": 0,
                                  "mac_address": b"\x02\x00\x00\x00\x00\x0d"})
                self.assertIsNotNone(peer["invoke_id"])


if __name__ == "__main__":
    unittest.main()
