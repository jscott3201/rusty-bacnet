"""``node.server`` (#2617): the ``BACnetServer`` of a ``BACnetNode``, on the
node's one address.

The read-only stance is checked on the wire with a raw B/IP socket, as raw
PDUs: a peer's WriteProperty, CreateObject and DeleteObject are denied with
SERVICES / SERVICE_REQUEST_DENIED and a TimeSynchronization leaves the clock
alone, while reads and discovery are answered. Its lifetime is the node's:
its own ``start()`` and ``stop()`` are refused, the node's close stops it, and
after a restart it serves the new run's objects.
"""
import asyncio
import datetime
import unittest

from rusty_bacnet import (
    BACnetClient, BACnetNode, BACnetServer, ObjectIdentifier, ObjectType,
    PropertyIdentifier, PropertyValue,
)
from test_node_cov import DENIED, Subscriber
from test_time_sync_policy import (
    TIME_SYNCHRONIZATION, UTC, UTC_TIME_SYNCHRONIZATION, time_sync_frame, udp_socket,
)

INSTANCE = 2617
DEVICE = ObjectIdentifier(ObjectType.DEVICE, INSTANCE)
AI1 = ObjectIdentifier(ObjectType.ANALOG_INPUT, 1)
PV = PropertyIdentifier.PRESENT_VALUE
WRITE_PROPERTY, CREATE_OBJECT, DELETE_OBJECT, READ_PROPERTY = 15, 10, 11, 12
# AI-1's Out_Of_Service written TRUE; an Analog Value created by type; AI-1
# deleted; AI-1's Present_Value read.
REQUESTS = {
    WRITE_PROPERTY: "0c 00 00 00 01 19 51 3e 11 3f",
    CREATE_OBJECT: "0e 09 02 0f",
    DELETE_OBJECT: "c4 00 00 00 01",
}
READ_PV = "0c 00 00 00 01 19 55"
CONFIRMED_COV_NOTIFICATION = 1
# Process 1, from device 5 about AI-1, 0 s left, Present_Value 3.0.
COV_NOTIFICATION = ("09 01 1c 02 00 00 05 2c 00 00 00 01 39 00"
                    " 4e 09 55 2e 44 40 40 00 00 2f 4f")


def endpoint(**keywords):
    """A B/IP node on loopback with AI-1 at 3.0."""
    owner = BACnetNode.bip(INSTANCE, interface="127.0.0.1", port=0,
                           broadcast_address="127.0.0.1", **keywords)
    owner.server.add_analog_input(1, "AI 1", present_value=3.0)
    return owner


class NodeServerWireTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.peer = Subscriber()
        self.addCleanup(self.peer.close)

    async def test_the_read_only_stance_denies_writes_creates_and_deletes(self):
        async with endpoint(mutation_policy="read_only") as owner:
            to = await owner.local_address()
            for invoke_id, (service, body) in enumerate(REQUESTS.items(), start=1):
                with self.subTest(service=service):
                    await self.peer.send(to, invoke_id, service, body)
                    reply = await self.peer.apdu()
                    self.assertEqual(reply[:3], bytes([0x50, invoke_id, service]))
                    self.assertIn(DENIED, reply)
            # Nothing changed: AI-1 is there and in service, no AV appeared.
            await self.peer.send(to, 9, READ_PROPERTY, READ_PV)
            reply = await self.peer.apdu()
            self.assertEqual(reply[:3], bytes([0x30, 9, READ_PROPERTY]))
            server = owner.server
            self.assertEqual(await server.read_property(AI1, PropertyIdentifier.OUT_OF_SERVICE),
                             PropertyValue.boolean(False))
            objects = await server.read_property(DEVICE, PropertyIdentifier.OBJECT_LIST)
            self.assertNotIn(ObjectType.ANALOG_VALUE,
                             {oid.object_type for oid in objects.value})

    async def test_a_given_policy_takes_the_same_requests(self):
        async with endpoint(mutation_policy="permissive") as owner:
            to = await owner.local_address()
            await self.peer.send(to, 1, WRITE_PROPERTY, REQUESTS[WRITE_PROPERTY])
            self.assertEqual(await self.peer.apdu(), bytes([0x20, 1, WRITE_PROPERTY]))
            await self.peer.send(to, 2, CREATE_OBJECT, REQUESTS[CREATE_OBJECT])
            # A ComplexACK naming the new object.
            self.assertEqual((await self.peer.apdu())[:3], bytes([0x30, 2, CREATE_OBJECT]))

    async def settled(self, server, admitted):
        """Wait until the server has admitted at least `admitted` unconfirmed
        requests and runs none; the admitted total."""
        async with asyncio.timeout(3):
            while True:
                counters = await server.request_admission_counters()
                if (counters["unconfirmed_admitted_total"] >= admitted
                        and counters["unconfirmed_active"] == 0):
                    return counters["unconfirmed_admitted_total"]
                await asyncio.sleep(0.01)

    async def year_after_a_time_sync(self, owner, service, year):
        """Send a time sync to `year` in `service` and read the Device's year."""
        server = owner.server
        admitted = await self.settled(server, 0)
        sock = udp_socket()
        self.addCleanup(sock.close)
        ip, port = (await owner.local_address()).rsplit(":", 1)
        when = datetime.datetime(year, 2, 3, 10, tzinfo=UTC)
        await asyncio.get_running_loop().sock_sendto(
            sock, time_sync_frame(when, service=service), (ip, int(port)))
        await self.settled(server, admitted + 1)
        return (await server.read_property(DEVICE, PropertyIdentifier.LOCAL_DATE)).value[0]

    async def test_time_synchronization_turned_off_is_off_whatever_the_mutation_policy(self):
        # Under the read-only stance, a permissive or deny-all policy and a
        # callable, which is never asked about it.
        asked = []

        def callable_policy(context):
            asked.append(context.service)
            return True

        for policy in ("read_only", "permissive", "deny_all", callable_policy):
            async with endpoint(mutation_policy=policy,
                                time_sync_policy={"enabled": False}) as owner:
                for service, year in ((TIME_SYNCHRONIZATION, 2001),
                                      (UTC_TIME_SYNCHRONIZATION, 2002)):
                    with self.subTest(policy=policy, service=service):
                        self.assertNotEqual(
                            await self.year_after_a_time_sync(owner, service, year), year)
        self.assertEqual(asked, [])

    async def test_an_empty_time_sync_policy_takes_both_services(self):
        # `{}` takes every valid request, as BACnetServer's default does; the
        # mutation policy has no say in it.
        for policy in ("read_only", "deny_all"):
            async with endpoint(mutation_policy=policy, time_sync_policy={}) as owner:
                for service, year in ((TIME_SYNCHRONIZATION, 2001),
                                      (UTC_TIME_SYNCHRONIZATION, 2002)):
                    with self.subTest(policy=policy, service=service):
                        self.assertEqual(
                            await self.year_after_a_time_sync(owner, service, year), year)

    async def test_the_node_is_discoverable_and_lists_the_servers_services(self):
        # The narrow responder answered no Who-Is and listed ReadProperty
        # alone (#2617).
        async with endpoint() as owner:
            address = await owner.local_address()
            async with BACnetClient.bip(interface="127.0.0.1", port=0,
                                        broadcast_address="127.0.0.1",
                                        apdu_timeout_ms=2000) as client:
                found = await client.discover(scope=address, low=INSTANCE, high=INSTANCE,
                                              wait=2)
            self.assertEqual([row.instance for row in found], [INSTANCE])
            server = owner.server
            services = (await server.read_property(
                DEVICE, PropertyIdentifier.PROTOCOL_SERVICES_SUPPORTED)).value.names
            for service in ("READ_PROPERTY", "READ_PROPERTY_MULTIPLE", "WRITE_PROPERTY",
                            "SUBSCRIBE_COV", "WHO_IS", "I_AM"):
                self.assertIn(service, services)
            self.assertGreater((await owner.status())["server_seat_apdus"], 0)

    async def test_the_nodes_client_answers_a_cov_notification(self):
        # Its server acknowledges only what no client took (#3029), and a
        # node always has its client: the server counts none.
        async with endpoint() as owner:
            to = await owner.local_address()
            await self.peer.send(to, 1, CONFIRMED_COV_NOTIFICATION, COV_NOTIFICATION)
            # A Simple-ACK.
            self.assertEqual(await self.peer.apdu(),
                             bytes([0x20, 1, CONFIRMED_COV_NOTIFICATION]))
            await self.peer.send(to, 2, CONFIRMED_COV_NOTIFICATION, "00")
            # A Reject, INVALID_TAG.
            self.assertEqual(await self.peer.apdu(), bytes([0x60, 2, 4]))
            await self.peer.quiet()
            status = await owner.status()
            self.assertEqual(status["server_seat_unclaimed_cov_notifications"], 0)


class NodeServerLifetimeTests(unittest.IsolatedAsyncioTestCase):
    async def test_the_nodes_server_is_a_bacnet_server_the_node_starts_and_stops(self):
        owner = endpoint()
        async with owner:
            server = owner.server
            self.assertIsInstance(server, BACnetServer)
            self.assertEqual(await server.read_property(AI1, PV), PropertyValue.real(3.0))
            for call in (server.start, server.stop):
                with self.subTest(call=call.__name__):
                    with self.assertRaisesRegex(RuntimeError, "is a node's"):
                        await call()
            with self.assertRaisesRegex(RuntimeError, "while the node runs"):
                server.add_analog_value(2, "Late")
            # Refused, and still serving.
            await server.write_property_local(AI1, PropertyIdentifier.OUT_OF_SERVICE,
                                              PropertyValue.boolean(True), source_object=None)
            self.assertEqual(await server.read_property(AI1, PropertyIdentifier.OUT_OF_SERVICE),
                             PropertyValue.boolean(True))
        with self.assertRaisesRegex(RuntimeError, "the node is not running"):
            await asyncio.wait_for(server.read_property(AI1, PV), 5)

    async def test_after_a_restart_the_server_reads_the_new_runs_objects(self):
        owner = endpoint()
        server = owner.server
        async with owner:
            await server.set_present_value_local(AI1, PropertyValue.real(8.0))
        server.add_analog_input(1, "AI 1", present_value=3.0)
        async with owner:
            self.assertIs(owner.server, server)
            self.assertEqual(await server.read_property(AI1, PV), PropertyValue.real(3.0))

    async def test_a_close_with_server_calls_in_flight_ends_them_all(self):
        owner = endpoint()
        await owner.start()
        server = owner.server

        async def read():
            try:
                return await server.read_property(AI1, PV)
            except RuntimeError as error:
                return error

        calls = [asyncio.ensure_future(read()) for _ in range(50)]
        await asyncio.sleep(0)
        results = await asyncio.wait_for(asyncio.gather(owner.close(), *calls), 10)
        for result in results[1:]:
            if isinstance(result, RuntimeError):
                self.assertIn("the node is not running", str(result))
            else:
                self.assertEqual(result, PropertyValue.real(3.0))


if __name__ == "__main__":
    unittest.main()
