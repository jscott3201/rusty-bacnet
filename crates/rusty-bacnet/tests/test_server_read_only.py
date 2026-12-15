"""``BACnetServer(mutation_policy="read_only")`` (#2617): the read-only
stance of the Rust ``read_only_server()``, as a keyword.

A raw B/IP socket plays the peer and the tests assert the reply PDUs: a
WriteProperty, CreateObject and DeleteObject are denied with SERVICES /
SERVICE_REQUEST_DENIED, while reads and the COV subscription services are
answered, which ``"deny_all"`` would refuse. Time synchronization is not a
mutation: ``time_sync_policy`` decides it, so a disabled policy beside
``"read_only"`` is the endpoint classes' old default stance, and the clock
is not set.
"""
import asyncio
import datetime
import unittest

from rusty_bacnet import (
    BACnetServer, ObjectIdentifier, ObjectType, PropertyIdentifier, PropertyValue,
)
from test_endpoint_cov import BODIES, DENIED, NOTIFIED_AS, Subscriber, notification, real
from test_time_sync_policy import (
    TIME_SYNCHRONIZATION, UTC, UTC_TIME_SYNCHRONIZATION, time_sync_frame, udp_socket,
)

INSTANCE = 503_902
DEVICE = ObjectIdentifier(ObjectType.DEVICE, INSTANCE)
AI1 = ObjectIdentifier(ObjectType.ANALOG_INPUT, 1)
WRITE_PROPERTY, CREATE_OBJECT, DELETE_OBJECT, READ_PROPERTY = 15, 10, 11, 12
# AI-1's Out_Of_Service written TRUE; an Analog Value created by type; AI-1
# deleted; AI-1's Present_Value read.
CHANGES = {
    WRITE_PROPERTY: "0c 00 00 00 01 19 51 3e 11 3f",
    CREATE_OBJECT: "0e 09 02 0f",
    DELETE_OBJECT: "c4 00 00 00 01",
}
READ_PV = "0c 00 00 00 01 19 55"


def server(**keywords):
    """A B/IP server on loopback with AI-1 at 10.0."""
    made = BACnetServer(INSTANCE, interface="127.0.0.1", port=0,
                        broadcast_address="127.0.0.1", **keywords)
    made.add_analog_input(1, "AI 1", present_value=10.0)
    return made


class ReadOnlyWireTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.peer = Subscriber()
        self.addCleanup(self.peer.close)

    async def running(self, **keywords):
        """A started server, stopped at the test's end, and its address."""
        made = server(**keywords)
        await made.start()

        async def stop():
            await made.stop()

        self.addAsyncCleanup(stop)
        return made, await made.local_address()

    async def test_writes_creates_and_deletes_are_denied(self):
        made, to = await self.running(mutation_policy="read_only")
        for invoke_id, (service, body) in enumerate(CHANGES.items(), start=1):
            with self.subTest(service=service):
                await self.peer.send(to, invoke_id, service, body)
                reply = await self.peer.apdu()
                # An Error PDU, SERVICES / SERVICE_REQUEST_DENIED.
                self.assertEqual(reply[:3], bytes([0x50, invoke_id, service]))
                self.assertIn(DENIED, reply)
        # A read is answered with a ComplexACK, and nothing changed: AI-1 is
        # there and in service, and no Analog Value appeared.
        await self.peer.send(to, 9, READ_PROPERTY, READ_PV)
        self.assertEqual((await self.peer.apdu())[:3], bytes([0x30, 9, READ_PROPERTY]))
        self.assertEqual(await made.read_property(AI1, PropertyIdentifier.OUT_OF_SERVICE),
                         PropertyValue.boolean(False))
        objects = await made.read_property(DEVICE, PropertyIdentifier.OBJECT_LIST)
        self.assertNotIn(ObjectType.ANALOG_VALUE, {oid.object_type for oid in objects.value})
        await self.peer.quiet()

    async def test_the_cov_subscription_services_are_answered(self):
        # Where "deny_all" refuses them: the one difference between the two.
        _, to = await self.running(mutation_policy="read_only")
        for invoke_id, (service, body) in enumerate(BODIES.items(), start=1):
            with self.subTest(service=service):
                await self.peer.send(to, invoke_id, service, body)
                # A SimpleACK, then the subscription's first notification.
                self.assertEqual(await self.peer.apdu(), bytes([0x20, invoke_id, service]))
                first = await self.peer.apdu()
                self.assertEqual(notification(first), (NOTIFIED_AS[service], invoke_id))
                self.assertIn(real(10.0), first)
        await self.peer.quiet()

    async def year_after_a_time_sync(self, made, to, service, year):
        """Send a time sync to `year` in `service` and read the Device's year."""
        admitted = await self.settled(made, 0)
        sock = udp_socket()
        self.addCleanup(sock.close)
        ip, port = to.rsplit(":", 1)
        when = datetime.datetime(year, 2, 3, 10, tzinfo=UTC)
        await asyncio.get_running_loop().sock_sendto(
            sock, time_sync_frame(when, service=service), (ip, int(port)))
        await self.settled(made, admitted + 1)
        return (await made.read_property(DEVICE, PropertyIdentifier.LOCAL_DATE)).value[0]

    async def settled(self, made, admitted):
        """Wait until the server has admitted at least `admitted` unconfirmed
        requests and runs none; the admitted total."""
        async with asyncio.timeout(3):
            while True:
                counters = await made.request_admission_counters()
                if (counters["unconfirmed_admitted_total"] >= admitted
                        and counters["unconfirmed_active"] == 0):
                    return counters["unconfirmed_admitted_total"]
                await asyncio.sleep(0.01)

    async def test_time_synchronization_is_the_time_sync_policys_to_decide(self):
        # "read_only" alone leaves BACnetServer()'s default, which sets the
        # clock; with a disabled policy beside it, the clock is not set.
        for time_sync_policy, applied in ((None, True), ({"enabled": False}, False)):
            made, to = await self.running(mutation_policy="read_only",
                                          time_sync_policy=time_sync_policy)
            for service, year in ((TIME_SYNCHRONIZATION, 2001),
                                  (UTC_TIME_SYNCHRONIZATION, 2002)):
                with self.subTest(time_sync_policy=time_sync_policy, service=service):
                    found = await self.year_after_a_time_sync(made, to, service, year)
                    self.assertEqual(found == year, applied, found)
            await made.stop()


class ReadOnlyConfigurationTests(unittest.TestCase):
    def test_read_only_is_taken_and_the_spelling_is_exact(self):
        BACnetServer(INSTANCE, port=0, mutation_policy="read_only")
        for wrong in ("readonly", "READ_ONLY", "read-only"):
            with self.subTest(wrong=wrong):
                with self.assertRaisesRegex(ValueError, "'read_only'"):
                    BACnetServer(INSTANCE, port=0, mutation_policy=wrong)


if __name__ == "__main__":
    unittest.main()
