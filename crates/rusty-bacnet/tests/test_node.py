"""``BACnetNode`` (#2617): one link, a full client and, with a Device, a full
server, made by its link's constructor.

What a peer may do is checked on the wire with a raw B/IP socket, as raw
PDUs: by default (``BACnetServer()``'s) a WriteProperty is acknowledged and
a TimeSynchronization sets the clock; ``mutation_policy="read_only"`` denies
the write and leaves time synchronization to ``time_sync_policy``. The
lifecycle is the node's: ``node.client`` and ``node.server`` are the same
objects for its life, their own start and stop are refused, a close then a
start serves the objects added since, and a refused start gives them back.
"""
import asyncio
import datetime
import socket
import unittest

import rusty_bacnet as rb
from rusty_bacnet import BACnetNode, ObjectIdentifier, ObjectType, PropertyIdentifier
from test_endpoint_cov import DENIED, Subscriber
from test_endpoint_server import REQUESTS, WRITE_PROPERTY
from test_time_sync_policy import (
    TIME_SYNCHRONIZATION, UTC, UTC_TIME_SYNCHRONIZATION, time_sync_frame, udp_socket,
)

INSTANCE = 2617
DEVICE = ObjectIdentifier(ObjectType.DEVICE, INSTANCE)
AI1 = ObjectIdentifier(ObjectType.ANALOG_INPUT, 1)
AV1 = ObjectIdentifier(ObjectType.ANALOG_VALUE, 1)
P = PropertyIdentifier
LOOPBACK = {"interface": "127.0.0.1", "port": 0, "broadcast_address": "127.0.0.1"}


def node(**keywords):
    """A B/IP node on loopback with AI-1 at 3.0."""
    owner = BACnetNode.bip(INSTANCE, **LOOPBACK, **keywords)
    owner.server.add_analog_input(1, "AI 1", present_value=3.0)
    return owner


def silent(**keywords):
    """A silent B/IP node on loopback."""
    return BACnetNode.bip(silent=True, **LOOPBACK, **keywords)


class ConstructionTests(unittest.TestCase):
    def test_the_class_itself_names_the_constructors(self):
        with self.assertRaisesRegex(TypeError, r"BACnetNode\.bip\(\.\.\.\)"):
            BACnetNode()
        with self.assertRaisesRegex(TypeError, "BACnetNode.ipv6"):
            BACnetNode(1)
        with self.assertRaisesRegex(TypeError, r"BACnetNode\.sc.*BACnetNode\.mstp"):
            BACnetNode()

    def test_exactly_one_of_device_instance_and_silent(self):
        for constructor, link in ((BACnetNode.bip, {}), (BACnetNode.ipv6, {"interface": "::1"}),
                                  (BACnetNode.mstp, {"serial_port": "/dev/null"})):
            with self.subTest(constructor=constructor.__name__):
                with self.assertRaisesRegex(ValueError, "device_instance.*silent=True"):
                    constructor(**link)
                with self.assertRaisesRegex(ValueError, "not both"):
                    constructor(1, silent=True, **link)

    def test_another_links_keyword_is_a_type_error(self):
        cases = {
            BACnetNode.bip: ({"hub": "wss://hub"}, {"vmac": b"\x01" * 6},
                             {"serial_port": "/dev/null"}, {"sc_hub": "wss://hub"}),
            BACnetNode.ipv6: ({"broadcast_address": "127.0.0.1"}, {"bbmd": None},
                              {"multicast": None}, {"hub": "wss://hub"},
                              {"ipv6_interface": "::1"}),
            BACnetNode.mstp: ({"interface": "127.0.0.1"}, {"port": 0}, {"hub": "wss://hub"},
                              {"vmac": b"\x01" * 6}, {"mstp_mac": 3}, {"mstp_baud": 9600}),
        }
        for constructor, keywords in cases.items():
            link = {BACnetNode.bip: {}, BACnetNode.ipv6: {"interface": "::1"},
                    BACnetNode.mstp: {"serial_port": "/dev/null"}}[constructor]
            for keyword in keywords:
                with self.subTest(constructor=constructor.__name__, keyword=keyword):
                    with self.assertRaisesRegex(TypeError, "unexpected keyword"):
                        constructor(1, **link, **keyword)

    def test_the_endpoint_names_are_gone(self):
        # `segmentation_supported` and `rpm_max_result_elements` take them.
        for keyword in ({"segmentation": None}, {"read_work_limit": 256}):
            with self.subTest(keyword=keyword):
                with self.assertRaisesRegex(TypeError, "unexpected keyword"):
                    BACnetNode.bip(1, **keyword)

    def test_a_silent_node_refuses_server_keywords_even_at_their_defaults(self):
        for keyword in ({"mutation_policy": "permissive"}, {"rpm_max_result_elements": 256},
                        {"dcc_policy": "deny_all"}, {"time_sync_policy": {}},
                        {"daylight_savings": False}, {"reinit_password": "secret"}):
            with self.subTest(keyword=keyword):
                with self.assertRaisesRegex(ValueError, "configures the node's server"):
                    silent(**keyword)

    def test_a_silent_node_refuses_device_keywords_even_at_their_defaults(self):
        for keyword in ({"vendor_id": 555}, {"device_name": "BACnet Device"},
                        {"network_port_instance": 1}, {"protocol_revision": 22},
                        {"segmentation_supported": rb.Segmentation.SEGMENTED_BOTH},
                        {"device_storage_path": "device.json"}):
            with self.subTest(keyword=keyword):
                with self.assertRaisesRegex(ValueError, "describes the node's Device"):
                    silent(**keyword)

    def test_a_silent_node_refuses_settings_no_request_can_use(self):
        for keyword, text in (({"max_apdu": 10}, "^max_apdu must be at least 50, got 10"),
                              ({"max_apdu": 49}, "^max_apdu must be at least 50, got 49"),
                              ({"apdu_segment_timeout_ms": 0}, "(?i)segment.*timeout"),
                              ({"apdu_segment_timeout_ms": 2**64 - 1}, "(?i)segment.*timeout")):
            with self.subTest(keyword=keyword):
                with self.assertRaisesRegex(ValueError, text):
                    silent(**keyword)
        silent(max_apdu=50)

    def test_a_silent_node_takes_the_request_and_client_keywords(self):
        owner = silent(apdu_timeout_ms=2000, apdu_retries=0, apdu_segment_timeout_ms=1000,
                       min_request_interval_ms=5, queue_capacity=8, max_apdu=480,
                       resolve_scope="global", watch_subscribe=False,
                       accept_complex_ack_for_simple_services=True)
        self.assertIsNone(owner.server)
        self.assertIsInstance(owner.client, rb.BACnetClient)
        self.assertEqual((owner.device_instance, owner.vendor_id, owner.protocol_revision),
                         (None, None, None))

    def test_a_node_with_a_device_states_it(self):
        owner = BACnetNode.bip(7, vendor_id=42, protocol_revision=24)
        self.assertEqual((owner.device_instance, owner.vendor_id, owner.protocol_revision),
                         (7, 42, 24))
        self.assertIsInstance(owner.server, rb.BACnetServer)
        # The same two objects every time.
        self.assertIs(owner.server, owner.server)
        self.assertIs(owner.client, owner.client)

    def test_the_server_keywords_are_read_by_the_servers_parser(self):
        with self.assertRaisesRegex(ValueError, "mutation_policy"):
            BACnetNode.bip(1, mutation_policy="sometimes")
        with self.assertRaises(ValueError):
            BACnetNode.bip(1, rpm_max_result_elements=0)

    def test_a_name_the_start_builds_is_refused(self):
        # The Device's Network Port is the start's: its name is taken.
        owner = BACnetNode.bip(1, network_port_instance=3)
        with self.assertRaisesRegex(ValueError, "duplicate object name"):
            owner.server.add_analog_value(1, "port-3")
        with self.assertRaisesRegex(ValueError, "duplicate object name"):
            owner.server.add_analog_value(1, "BACnet Device")


def mstp(device_instance=1, **keywords):
    """A node on a serial port that isn't there; construction opens none."""
    return BACnetNode.mstp(device_instance, serial_port="/no/such/serial", **keywords)


class MstpConstructionTests(unittest.TestCase):
    """What needs no bus; a peer's side of it is tested in Rust, over an
    injected serial port (``src/node/links/mstp_tests.rs``)."""

    def test_max_apdu_is_bound_by_the_links_frames(self):
        for node in ({}, {"device_instance": None, "silent": True}):
            with self.subTest(node=node):
                mstp(**node)
                mstp(**node, max_apdu=480)
                with self.assertRaisesRegex(
                        ValueError, r"max_apdu 1476 exceeds MS/TP transport bound 480 "
                                    r"\(extended_frames=True carries up to 1476\)"):
                    mstp(**node, max_apdu=1476)
                mstp(**node, max_apdu=1476, extended_frames=True)
        # The other links carry 1476.
        BACnetNode.bip(1, max_apdu=1476)

    def test_an_error_names_the_keyword_as_it_was_written(self):
        for keywords, text in (({"mac": 128}, "^mac must be"),
                               ({"mac": 4, "max_master": 3}, "^mac must be <= max_master"),
                               ({"max_master": 128}, "^max_master"),
                               ({"max_info_frames": 0}, "^max_info_frames"),
                               ({"baud": 300}, "^baud must be one of"),
                               ({"echo_grace_ms": 5}, "^echo_grace_ms needs echo=True"),
                               ({"echo": True, "echo_grace_ms": 0}, "^echo_grace_ms"),
                               ({"transmit_latency_pad_ms": 10**6}, "transmit_latency_pad"),
                               ({"usage_timeout_ms": 1}, "usage_timeout"),
                               ({"reply_timeout_ms": 1}, "reply_timeout")):
            for node in ({}, {"device_instance": None, "silent": True}):
                with self.subTest(keywords=keywords, node=node):
                    with self.assertRaisesRegex(ValueError, text) as raised:
                        mstp(**node, **keywords)
                    self.assertNotIn("mstp_", str(raised.exception))

    def test_a_node_on_mstp_has_no_network_port_to_describe(self):
        for keyword, value in (("network_number", 0), ("network_port_instance", 1),
                               ("registered_network_port", 1)):
            with self.subTest(keyword=keyword):
                with self.assertRaisesRegex(ValueError, f"{keyword} describes a Network Port"):
                    mstp(**{keyword: value})

    def test_a_binding_is_a_station_and_never_the_nodes_own(self):
        sink = ObjectIdentifier(ObjectType.DEVICE, 9)
        source = {"mac": 3, "mutation_policy": "read_only",
                  "source_audit_reporter": ObjectIdentifier(ObjectType.AUDIT_REPORTER, 1)}
        device = {"kind": "device", "object_identifier": sink}
        mstp(**source, audit_recipient=device, audit_device_bindings=[(sink, "2")])
        with self.assertRaises(ValueError):
            mstp(**source, audit_recipient=device,
                 audit_device_bindings=[(sink, "127.0.0.1:47808")])
        with self.assertRaises(ValueError):
            mstp(**source, audit_recipient={"kind": "address", "network_number": 0,
                                            "mac_address": b"\x03"})


class NodeLifecycleTests(unittest.IsolatedAsyncioTestCase):
    async def test_the_roles_own_start_and_stop_are_refused(self):
        owner = node()
        async with owner:
            for call in (owner.client.stop, owner.server.stop, owner.server.start):
                with self.subTest(call=call.__name__):
                    with self.assertRaisesRegex(RuntimeError, "node's"):
                        await call()
            with self.assertRaisesRegex(RuntimeError, "node's"):
                async with owner.client:
                    pass

    async def test_client_calls_outside_a_run_raise_a_state_error(self):
        owner = node()
        with self.assertRaisesRegex(rb.BacnetStateError, "node is not running") as raised:
            await owner.client.who_is()
        self.assertEqual(raised.exception.state, "not_running")
        with self.assertRaises(rb.BacnetStateError):
            await owner.server.read_property(AI1, P.PRESENT_VALUE)
        async with owner:
            await owner.client.who_is()
        with self.assertRaisesRegex(rb.BacnetStateError, "node is not running"):
            await owner.client.who_is()
        with self.assertRaises(rb.BacnetStateError):
            await owner.local_address()

    async def test_objects_are_added_before_a_start_and_again_after_a_close(self):
        owner = node()
        async with silent() as peer:
            async with owner:
                with self.assertRaisesRegex(rb.BacnetStateError, "while the node runs"):
                    owner.server.add_analog_value(1, "AV 1")
                address = await owner.local_address()
                value = await peer.client.read_property(address, AI1, P.PRESENT_VALUE)
                self.assertEqual(value, rb.PropertyValue.real(3.0))
                # A peer writes it; the next run won't have it.
                await peer.client.write_property(address, AI1, P.OUT_OF_SERVICE,
                                                 rb.PropertyValue.boolean(True))
            # The start took AI-1: after the close the program adds again.
            owner.server.add_analog_input(1, "AI 1", present_value=4.0)
            owner.server.add_analog_value(1, "AV 1")
            async with owner:
                address = await owner.local_address()
                self.assertEqual(
                    await peer.client.read_property(address, AI1, P.PRESENT_VALUE),
                    rb.PropertyValue.real(4.0))
                self.assertEqual(
                    await peer.client.read_property(address, AI1, P.OUT_OF_SERVICE),
                    rb.PropertyValue.boolean(False))
                await peer.client.read_property(address, AV1, P.OBJECT_NAME)

    async def test_the_nodes_client_works_on_a_second_run(self):
        owner = node()
        other = BACnetNode.bip(INSTANCE + 1, **LOOPBACK)
        other.server.add_analog_input(1, "AI 1", present_value=5.0)
        async with other:
            target = await other.local_address()
            for run in (1, 2):
                with self.subTest(run=run):
                    async with owner:
                        value = await owner.client.read_property(target, AI1, P.PRESENT_VALUE)
                        self.assertEqual(value, rb.PropertyValue.real(5.0))

    async def test_a_restart_without_new_objects_serves_the_device_alone(self):
        owner = node()
        async with silent() as peer:
            async with owner:
                pass
            async with owner:
                address = await owner.local_address()
                with self.assertRaises(rb.BacnetError):
                    await peer.client.read_property(address, AI1, P.PRESENT_VALUE)
                objects = await owner.server.read_property(DEVICE, P.OBJECT_LIST)
                self.assertNotIn(AI1, objects.value)

    async def test_a_refused_start_gives_the_objects_back(self):
        # A source Audit Reporter that wasn't added is refused once the
        # start has taken the objects.
        reporter = ObjectIdentifier(ObjectType.AUDIT_REPORTER, 1)
        sink = ObjectIdentifier(ObjectType.DEVICE, 9)
        owner = node(mutation_policy="read_only", source_audit_reporter=reporter,
                     audit_recipient={"kind": "device", "object_identifier": sink})
        with self.assertRaisesRegex(ValueError, "Audit Reporter 1, which was not added"):
            await owner.start()
        owner.server.add_audit_reporter(1, "Source", audit_level="audit_all",
                                        auditable_operations=1)
        async with owner:
            value = await owner.server.read_property(AI1, P.PRESENT_VALUE)
            self.assertEqual(value, rb.PropertyValue.real(3.0))

    async def test_one_audit_recipient(self):
        reporter = ObjectIdentifier(ObjectType.AUDIT_REPORTER, 1)
        sink = ObjectIdentifier(ObjectType.DEVICE, 9)
        owner = node(mutation_policy="read_only", source_audit_reporter=reporter,
                     audit_recipient={"kind": "device", "object_identifier": sink})
        owner.server.add_audit_reporter(1, "Source", audit_level="audit_all",
                                        auditable_operations=1)
        owner.server.configure_audit_recipient({"kind": "device", "object_identifier": sink})
        with self.assertRaisesRegex(ValueError, "one Audit recipient"):
            await owner.start()

    async def test_a_reinit_password_needs_a_handler(self):
        owner = node(reinit_password="secret")
        with self.assertRaisesRegex(rb.BacnetError, "reinit_password needs on_reinitialize"):
            await owner.start()
        # Refused before the link opened, with the objects kept.
        with self.assertRaisesRegex(ValueError, "duplicate"):
            owner.server.add_analog_input(1, "AI 1")
        await owner.close()

    async def test_an_ipv6_port_in_use_gives_the_objects_back(self):
        # The B/IPv6 link binds only as the Rust node starts, with the
        # objects in its database.
        with socket.socket(socket.AF_INET6, socket.SOCK_DGRAM) as taken:
            taken.bind(("::1", 0))
            port = taken.getsockname()[1]
            owner = BACnetNode.ipv6(1234, interface="::1", port=port)
            owner.server.add_analog_input(1, "AI 1", present_value=3.0)
            with self.assertRaises(rb.BacnetError):
                await owner.start()
            with self.assertRaisesRegex(ValueError, "duplicate"):
                owner.server.add_analog_input(1, "AI 1")
        async with owner:
            value = await owner.server.read_property(AI1, P.PRESENT_VALUE)
            self.assertEqual(value, rb.PropertyValue.real(3.0))

    async def test_a_serial_port_that_does_not_open_gives_the_objects_back(self):
        owner = mstp(1234)
        owner.server.add_analog_input(1, "AI 1", present_value=3.0)
        for attempt in (1, 2):
            with self.subTest(attempt=attempt):
                with self.assertRaises(rb.BacnetTransportError):
                    await owner.start()
                with self.assertRaisesRegex(ValueError, "duplicate"):
                    owner.server.add_analog_input(1, "AI 1")

    async def test_a_start_from_another_loop_leaves_the_runs_loop(self):
        # after_reinitialize runs on the loop of the start that ran the
        # node. A second start, refused, or an `async with` that takes the
        # running node, from another loop, does not repoint it.
        ran_on = []
        owner = node(on_reinitialize=lambda request: None,
                     after_reinitialize=lambda request: ran_on.append(asyncio.get_running_loop()))

        def elsewhere():
            async def attempts():
                with self.assertRaises(RuntimeError):
                    await owner.start()
                await owner.__aenter__()
            asyncio.run(attempts())

        async with owner:
            await asyncio.to_thread(elsewhere)
            client = rb.BACnetClient(interface="127.0.0.1", port=0, apdu_timeout_ms=1000)
            async with client:
                await client.reinitialize_device(await owner.local_address(),
                                                rb.ReinitializedState.COLDSTART)
            async with asyncio.timeout(5):
                while not ran_on:
                    await asyncio.sleep(0.01)
        self.assertIs(ran_on[0], asyncio.get_running_loop())

    async def test_a_silent_node_answers_no_who_is(self):
        async with silent() as quiet, node() as device, silent() as asker:
            self.assertIsNone(quiet.server)
            status = await quiet.status()
            self.assertEqual((status["device_instance"], status["vendor_id"]), (None, None))
            self.assertEqual(status["transport"], "bip")
            found = await asker.client.discover(scope=await quiet.local_address(), wait=0.3)
            self.assertEqual(found, [])
            [row] = await asker.client.discover(scope=await device.local_address(), wait=1.0)
            self.assertEqual(row.instance, INSTANCE)
            with self.assertRaises(rb.BacnetError):
                await quiet.broadcast_i_am()

    async def test_status_has_the_endpoint_status_keys(self):
        async with node() as owner:
            status = await owner.status()
        self.assertEqual(status["device_instance"], INSTANCE)
        self.assertEqual(status["transport"], "bip")
        self.assertTrue(status["is_running"])
        async with rb.BipEndpoint(1, **LOOPBACK) as endpoint:
            self.assertEqual(set(status), set(await endpoint.status()))

    async def test_an_ipv6_node_names_its_vmac(self):
        async with BACnetNode.ipv6(1234, interface="::1", port=0) as owner:
            self.assertEqual(await owner.local_address(), "bip6:0x0004D2")
            self.assertEqual((await owner.status())["transport"], "ipv6")


class NodeWireTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.peer = Subscriber()
        self.addCleanup(self.peer.close)

    async def write_reply(self, owner):
        await self.peer.send(await owner.local_address(), 1, WRITE_PROPERTY,
                             REQUESTS[WRITE_PROPERTY])
        return await self.peer.apdu()

    async def settled(self, server, admitted):
        async with asyncio.timeout(3):
            while True:
                counters = await server.request_admission_counters()
                if (counters["unconfirmed_admitted_total"] >= admitted
                        and counters["unconfirmed_active"] == 0):
                    return counters["unconfirmed_admitted_total"]
                await asyncio.sleep(0.01)

    async def year_after_a_time_sync(self, owner, service, year):
        admitted = await self.settled(owner.server, 0)
        sock = udp_socket()
        self.addCleanup(sock.close)
        ip, port = (await owner.local_address()).rsplit(":", 1)
        when = datetime.datetime(year, 2, 3, 10, tzinfo=UTC)
        await asyncio.get_running_loop().sock_sendto(
            sock, time_sync_frame(when, service=service), (ip, int(port)))
        await self.settled(owner.server, admitted + 1)
        return (await owner.server.read_property(DEVICE, P.LOCAL_DATE)).value[0]

    async def test_by_default_a_peer_writes_and_sets_the_clock(self):
        async with node() as owner:
            # A SimpleACK for the WriteProperty.
            self.assertEqual(await self.write_reply(owner), bytes([0x20, 1, WRITE_PROPERTY]))
            self.assertEqual(await owner.server.read_property(AI1, P.OUT_OF_SERVICE),
                             rb.PropertyValue.boolean(True))
            for service, year in ((TIME_SYNCHRONIZATION, 2001), (UTC_TIME_SYNCHRONIZATION, 2002)):
                with self.subTest(service=service):
                    self.assertEqual(await self.year_after_a_time_sync(owner, service, year), year)

    async def test_read_only_denies_the_write_and_leaves_the_clock_to_its_policy(self):
        async with node(mutation_policy="read_only") as owner:
            reply = await self.write_reply(owner)
            self.assertEqual(reply[:3], bytes([0x50, 1, WRITE_PROPERTY]))
            self.assertIn(DENIED, reply)
            self.assertEqual(await self.year_after_a_time_sync(owner, TIME_SYNCHRONIZATION, 2003),
                             2003)
        # The endpoint classes' stance: read-only and time sync off.
        async with node(mutation_policy="read_only",
                        time_sync_policy={"enabled": False}) as owner:
            self.assertNotEqual(
                await self.year_after_a_time_sync(owner, TIME_SYNCHRONIZATION, 2004), 2004)


if __name__ == "__main__":
    unittest.main()
