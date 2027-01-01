"""``BACnetNode.router`` (#3191): a client and a Device on the application
port of a ``BACnetRouter``.

The node has the router's address on each of the router's networks, answers
each network there, and its client reaches the devices on every one of them.
A router makes one port per start, which one start of a node or of a client
takes. Every network is a B/IP port on 127.0.0.1 with its own UDP port, as in
test_router_application.py; a client alone on the port is there.
"""
import asyncio
import contextlib
import unittest

import rusty_bacnet as rb
from rusty_bacnet import BACnetNode, ObjectIdentifier, ObjectType, PropertyIdentifier
from test_bip_modes import accepted_registration, eventually
from test_router_application import bbmd_port, cleanup

BASE = 319100
INSTANCE = BASE + 100
DEVICE = ObjectIdentifier(ObjectType.DEVICE, INSTANCE)
AI0 = ObjectIdentifier(ObjectType.ANALOG_INPUT, 0)
REPORTER = ObjectIdentifier(ObjectType.AUDIT_REPORTER, 1)
SINK = ObjectIdentifier(ObjectType.DEVICE, BASE + 9)
P = PropertyIdentifier
PV = P.PRESENT_VALUE


def router_on(*networks):
    """A router with a port on each network, and an application port."""
    return rb.BACnetRouter([bbmd_port(network) for network in networks], application=True)


def hosted(router, instance=INSTANCE, **keywords):
    """A node on `router` with AI-0 at 42.25."""
    owner = BACnetNode.router(router, instance, apdu_timeout_ms=2000, **keywords)
    owner.server.add_analog_input(0, "Hosted sensor", 62, 42.25)
    return owner


def holds_ai0(owner):
    """Whether node.server holds AI-0: adding it again is a duplicate."""
    try:
        owner.server.add_analog_input(0, "Hosted sensor", 62, 42.25)
    except ValueError as error:
        return "duplicate" in str(error)
    return False


class ConstructionTests(unittest.TestCase):
    def test_a_node_needs_a_router_with_an_application(self):
        with self.assertRaisesRegex(
                ValueError, r"a node on the router needs BACnetRouter\(..., application=True\)"):
            BACnetNode.router(rb.BACnetRouter([bbmd_port(1)]), 1)
        with self.assertRaises(TypeError):
            BACnetNode.router()
        with self.assertRaises(TypeError):
            BACnetNode.router(1)
        with self.assertRaisesRegex(TypeError, r"BACnetNode\.router\(\.\.\.\)"):
            BACnetNode()

    def test_exactly_one_of_device_instance_and_silent(self):
        router = router_on(1)
        with self.assertRaisesRegex(ValueError, "device_instance.*silent=True"):
            BACnetNode.router(router)
        with self.assertRaisesRegex(ValueError, "not both"):
            BACnetNode.router(router, 1, silent=True)
        silent = BACnetNode.router(router, silent=True)
        self.assertIsNone(silent.server)
        self.assertIsInstance(silent.client, rb.BACnetClient)
        with self.assertRaisesRegex(ValueError, "configures the node's server"):
            BACnetNode.router(router, silent=True, mutation_policy="read_only")

    def test_another_links_keyword_is_a_type_error(self):
        for keyword in ({"interface": "127.0.0.1"}, {"port": 0}, {"hub": "wss://hub"},
                        {"vmac": b"\x01" * 6}, {"serial_port": "/dev/null"}, {"bbmd": None}):
            with self.subTest(keyword=keyword):
                with self.assertRaisesRegex(TypeError, "unexpected keyword"):
                    BACnetNode.router(router_on(1), 1, **keyword)

    def test_the_keywords_of_one_network_port_say_what_to_add(self):
        # A router has a Network Port per port, so one described by keyword
        # would be wrong for the others: refused even at the defaults.
        for keyword, value in (("network_number", 0), ("network_number", 1),
                               ("network_port_instance", 1), ("registered_network_port", 1)):
            with self.subTest(keyword=keyword, value=value):
                with self.assertRaisesRegex(
                        ValueError, f"^{keyword} describes a node's one Network Port.*node.server "
                                    r"before the start, with add_bip_network_port\(..., "
                                    r"network_number=\.\.\.\)"):
                    BACnetNode.router(router_on(1), 1, **{keyword: value})

    def test_a_timeout_of_a_minute_or_more_is_taken(self):
        for keyword in ("apdu_timeout_ms", "apdu_segment_timeout_ms"):
            for value in (60000, 600000):
                with self.subTest(keyword=keyword, value=value):
                    BACnetNode.router(router_on(1), 1, **{keyword: value})

    def test_audit_bindings_name_a_network(self):
        source = {"mutation_policy": "read_only", "source_audit_reporter": REPORTER}
        device = {"kind": "device", "object_identifier": SINK}
        router = router_on(1, 5)
        for address in ("5:0x7f000001bac0", rb.RoutedTarget(5, "127.0.0.1:47808")):
            with self.subTest(address=address):
                BACnetNode.router(router, INSTANCE, **source, audit_recipient=device,
                                  audit_device_bindings=[(SINK, address)])
        # A link address names no one station on a router.
        for address in ("127.0.0.1:47808", "7", "02:00:00:00:00:08"):
            with self.subTest(address=address):
                with self.assertRaises(ValueError):
                    BACnetNode.router(router, INSTANCE, **source, audit_recipient=device,
                                      audit_device_bindings=[(SINK, address)])
        with self.assertRaisesRegex(ValueError, "audit_recipient must be a Device on a router"):
            BACnetNode.router(router, INSTANCE, **source, audit_recipient={
                "kind": "address", "network_number": 0,
                "mac_address": bytes([127, 0, 0, 1, 0xBA, 0xC0])})


class RouterNodeTests(unittest.IsolatedAsyncioTestCase):
    async def started(self, router):
        """Start `router` and return its ports."""
        await router.start()
        self.addAsyncCleanup(cleanup, router.close)
        return await router.ports()

    async def run_node(self, owner):
        await asyncio.wait_for(owner.start(), 10)
        self.addAsyncCleanup(cleanup, owner.close)

    async def peer(self, port):
        """A client on `port`'s network, a foreign device of its BBMD."""
        client = rb.BACnetClient.bip(interface="127.0.0.1", port=0, apdu_timeout_ms=2000,
                                     foreign_device=rb.ForeignDevice(port.address, ttl=60))
        await client.__aenter__()
        self.addAsyncCleanup(cleanup, client.stop)
        await accepted_registration(client)
        return client

    async def device(self, instance, port, value):
        """A server with AI-0 at `value` on `port`'s network."""
        server = rb.BACnetServer.bip(instance, interface="127.0.0.1", port=0,
                                     foreign_device=rb.ForeignDevice(port.address, ttl=60))
        server.add_analog_input(0, f"Sensor {instance}", 62, value)
        await server.start()
        self.addAsyncCleanup(cleanup, server.stop)
        await accepted_registration(server)
        return server

    async def refused_as_taken(self, start):
        """`start` finds the port taken, and is told what to do."""
        with self.assertRaisesRegex(
                RuntimeError, r"already taken.*restart the router, with close\(\) and start\(\)"):
            await asyncio.wait_for(start(), 10)

    async def test_a_device_and_a_client_on_every_network(self):
        router = router_on(1, 5)
        ports = await self.started(router)
        owner = hosted(router)
        for number, port in zip((1, 5), ports):
            # The instance is the port's Port ID (Clause 12.56.1), from 1.
            owner.server.add_bip_network_port(
                port.index + 1, f"Port {number}", network_number=number, ip_address="127.0.0.1",
                udp_port=int(port.address.rpartition(":")[2]))
        await self.run_node(owner)
        status = await owner.status()
        self.assertEqual((status["transport"], status["max_apdu"]), ("router", 1476))
        self.assertEqual(await owner.local_address(), ports[0].address)
        self.assertEqual(status["local_address"], ports[0].address)
        for network, port in zip((1, 5), ports):
            await self.device(BASE + network, port, 20.5 + network)
        for network, port in zip((1, 5), ports):
            with self.subTest(network=network):
                # From outside: the node is at the router's address on this
                # network, and answers a Who-Is there.
                peer = await self.peer(port)
                [found] = await eventually(
                    lambda: peer.discover(wait=0.5, low=INSTANCE, high=INSTANCE), seconds=10)
                self.assertEqual((found.address, found.network), (port.address, 0))
                # The answer to a read, and the node's client's own read of
                # the device on this network, at once.
                [row] = await eventually(
                    lambda: owner.client.discover(wait=0.5, low=BASE + network,
                                                  high=BASE + network), seconds=10)
                self.assertEqual(row.network, network)
                theirs, ours = await asyncio.wait_for(asyncio.gather(
                    peer.read_property(port.address, AI0, PV),
                    owner.client.read_property_from_device(BASE + network, AI0, PV)), 10)
                self.assertAlmostEqual(theirs.value, 42.25)
                self.assertAlmostEqual(ours.value, 20.5 + network)
                # The Network Port added for this router port.
                number = await peer.read_property(
                    port.address, ObjectIdentifier(ObjectType.NETWORK_PORT, port.index + 1),
                    P.NETWORK_NUMBER)
                self.assertEqual(number.value, network)

    async def test_a_segmented_answer_comes_back_on_its_network(self):
        # The Object_List of 300 objects doesn't fit one 480-octet APDU.
        router = router_on(1, 5)
        ports = await self.started(router)
        owner = hosted(router, max_apdu=480)
        for number in range(300):
            owner.server.add_analog_value(number, f"AV {number}")
        await self.run_node(owner)
        for port in ports:
            with self.subTest(port=port.address):
                peer = await self.peer(port)
                listed = await asyncio.wait_for(
                    peer.read_property(port.address, DEVICE, P.OBJECT_LIST), 10)
                self.assertGreaterEqual(len(listed.value), 302)

    async def test_a_silent_node_answers_no_who_is(self):
        router = router_on(1)
        [port] = await self.started(router)
        silent = BACnetNode.router(router, silent=True, apdu_timeout_ms=2000)
        await self.run_node(silent)
        await self.device(BASE + 1, port, 21.5)
        peer = await self.peer(port)

        async def heard():
            rows = await peer.discover(wait=0.5)
            return [(row.instance, row.address) for row in rows if row.instance == BASE + 1]
        # The Who-Is reaches the network, and the one Device on it answers.
        self.assertTrue(await eventually(heard, seconds=10))
        rows = await peer.discover(wait=0.5)
        self.assertEqual([row.instance for row in rows], [BASE + 1])
        await eventually(lambda: silent.client.discover(wait=0.5, low=BASE + 1, high=BASE + 1),
                         seconds=10)
        value = await silent.client.read_property_from_device(BASE + 1, AI0, PV)
        self.assertAlmostEqual(value.value, 21.5)
        with self.assertRaises(rb.BacnetError):
            await silent.broadcast_i_am()

    async def test_one_stack_per_router_start(self):
        router = router_on(1)
        owner = hosted(router)
        client = rb.BACnetClient.router(router)
        # Nothing is taken from a router that doesn't run.
        with self.assertRaisesRegex(rb.BacnetStateError, "start the router before"):
            await owner.start()
        self.assertTrue(holds_ai0(owner))
        await self.started(router)
        await owner.start()
        other = hosted(router, INSTANCE + 1)
        await self.refused_as_taken(other.start)
        await self.refused_as_taken(client.__aenter__)
        self.assertTrue(holds_ai0(other))
        await owner.close()
        # The port went with the run: the node adds its objects again, and
        # still needs the router's next start.
        self.assertFalse(holds_ai0(owner))
        await self.refused_as_taken(owner.start)
        self.assertTrue(holds_ai0(owner))
        await router.close()
        [port] = await self.started(router)
        await self.run_node(owner)
        peer = await self.peer(port)
        self.assertAlmostEqual((await peer.read_property(port.address, AI0, PV)).value, 42.25)

    async def test_a_client_leaves_none_for_a_node(self):
        router = router_on(1)
        await self.started(router)
        async with rb.BACnetClient.router(router):
            await self.refused_as_taken(hosted(router).start)

    async def test_a_configuration_fault_leaves_the_port(self):
        # Both are found before the start takes the router's port: a password
        # for ReinitializeDevice with nothing to carry one out, and a
        # Reporter that source_audit_reporter names and nobody added. What
        # a failure after the port does is in src/node/class_tests.rs.
        router = router_on(1)
        [port] = await self.started(router)
        for error, keywords in (
                (rb.BacnetError, {"reinit_password": "secret"}),
                (ValueError, {"mutation_policy": "read_only", "source_audit_reporter": REPORTER,
                              "audit_recipient": {"kind": "device", "object_identifier": SINK},
                              "audit_device_bindings": [(SINK, "1:0x7f000001bac0")]})):
            with self.subTest(keywords=keywords):
                broken = hosted(router, **keywords)
                with self.assertRaises(error):
                    await broken.start()
                self.assertTrue(holds_ai0(broken))
        # The one whose Reporter was missing runs on this router start.
        broken.server.add_audit_reporter(
            1, "Source", audit_level="none",
            auditable_operations=1 << rb.AuditOperation.WRITE.to_raw())
        await self.run_node(broken)
        peer = await self.peer(port)
        self.assertAlmostEqual((await peer.read_property(port.address, AI0, PV)).value, 42.25)

    async def test_a_forwarders_port_filter_names_the_routers_ports(self):
        # A router's ports are 1 to n, in the order it was given them
        # (#3379). Port 0 is that of a device with one network port.
        router = router_on(1, 5)
        ports = await self.started(router)
        refused = hosted(router)
        refused.server.add_notification_forwarder(7, "Forwarder", port_filter=[(0, True)])
        with self.assertRaisesRegex(rb.BacnetError, "Notification Forwarder 7: on a router "
                                                    "its Port_Filter.*Port IDs 1 to 2"):
            await refused.start()
        self.assertTrue(holds_ai0(refused))
        # The refused start left the router's port to this one.
        owner = hosted(router)
        owner.server.add_notification_forwarder(1, "Filled in")
        owner.server.add_notification_forwarder(2, "Given", port_filter=[(2, True), (1, False)])
        await self.run_node(owner)
        peer = await self.peer(ports[0])
        for instance, expected in ((1, [(1, True), (2, True)]), (2, [(2, True), (1, False)])):
            with self.subTest(instance=instance):
                read = await peer.read_property(
                    ports[0].address, ObjectIdentifier(ObjectType.NOTIFICATION_FORWARDER, instance),
                    P.PORT_FILTER)
                self.assertEqual(read.value, expected)

    async def test_the_router_forwards_on_after_its_node(self):
        router = router_on(1, 5)
        ports = await self.started(router)
        owner = hosted(router)
        await owner.start()
        await self.device(BASE + 5, ports[1], 25.5)
        peer = await self.peer(ports[0])
        await asyncio.wait_for(owner.close(), 10)

        async def found():
            return await peer.discover(wait=0.5, low=BASE + 5, high=BASE + 5, scope="global")
        [row] = await eventually(found, seconds=10)
        self.assertEqual(row.network, 5)
        value = await asyncio.wait_for(
            peer.read_property_from_device(BASE + 5, AI0, PV), 10)
        self.assertAlmostEqual(value.value, 25.5)

    async def test_a_router_closed_first_leaves_the_node_failing_cleanly(self):
        router = router_on(1)
        [port] = await self.started(router)
        owner = hosted(router)
        await self.run_node(owner)
        await self.device(BASE + 1, port, 21.5)
        await eventually(lambda: owner.client.discover(wait=0.5, low=BASE + 1, high=BASE + 1),
                         seconds=10)
        await asyncio.wait_for(router.close(), 10)
        # At once, not by timing out, as this side's closed state.
        for call in (lambda: owner.client.read_property_from_device(BASE + 1, AI0, PV),
                     lambda: owner.client.who_is(scope="global"),
                     owner.broadcast_i_am):
            with self.assertRaises(rb.BacnetStateError) as caught:
                await asyncio.wait_for(call(), 1)
            self.assertEqual(caught.exception.state, "closed")
        await asyncio.wait_for(owner.close(), 10)

    async def test_a_local_address_names_no_station(self):
        router = router_on(1)
        [port] = await self.started(router)
        owner = hosted(router)
        await self.run_node(owner)
        with self.assertRaisesRegex(ValueError, "a client on a router is on each of"):
            await asyncio.wait_for(owner.client.device(port.address), 10)
        with self.assertRaisesRegex(rb.BacnetError, "names no one station"):
            await asyncio.wait_for(owner.client.read_property(port.address, AI0, PV), 10)

    async def test_a_cancelled_start_leaves_a_node_that_starts(self):
        # Wherever the cancel lands, the node and the router's next start
        # work: the port and the objects are each back or spent.
        for turns in range(8):
            with self.subTest(turns=turns):
                router = router_on(1)
                await router.start()
                owner = hosted(router)

                async def start(owner=owner):
                    await owner.start()
                task = asyncio.create_task(start())
                for _ in range(turns):
                    await asyncio.sleep(0)
                task.cancel()
                with contextlib.suppress(asyncio.CancelledError):
                    await asyncio.wait_for(task, 10)
                await asyncio.wait_for(owner.close(), 10)
                holds_ai0(owner)
                await router.close()
                await router.start()
                await asyncio.wait_for(owner.start(), 10)
                [port] = await router.ports()
                async with rb.BACnetClient.bip(interface="127.0.0.1", port=0) as peer:
                    value = await peer.read_property(port.address, AI0, PV)
                self.assertAlmostEqual(value.value, 42.25)
                await asyncio.wait_for(owner.close(), 10)
                await asyncio.wait_for(router.close(), 10)


if __name__ == "__main__":
    unittest.main()
