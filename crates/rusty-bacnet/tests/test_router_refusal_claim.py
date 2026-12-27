"""What a refused request says of its device (#3244).

A raw B/IP peer stands in for a router to network 9 whose route goes just
after it delivered a write. Its reject names the network and no message, so
``reached_device`` is ``False`` only when nothing else the client sent there
can have drawn it, and never on an endpoint, whose server sends there too.
"""
import asyncio
import unittest

import rusty_bacnet as rb
from bvll_peer import RawPeer, bvll

AO_1 = rb.ObjectIdentifier(rb.ObjectType.ANALOG_OUTPUT, 1)
PV = rb.PropertyIdentifier.PRESENT_VALUE
REJECT = bvll(0x0A, bytes([0x01, 0x80, 0x03, 0x01, 0x00, 0x09]))
# A ConfirmedCOVNotification from station 0x10 on network 9, invoke ID 77:
# subscriber 1, device 100, analog-input 1, 60 s, Present_Value 1.0.
NOTIFICATION = bvll(0x0A, bytes([
    0x01, 0x0C, 0x00, 0x09, 0x01, 0x10,
    0x00, 0x04, 77, 1,
    0x09, 1, 0x1C, 0x02, 0x00, 0x00, 100, 0x2C, 0x00, 0x00, 0x00, 1, 0x39, 60,
    0x4E, 0x09, 85, 0x2E, 0x44, 0x3F, 0x80, 0x00, 0x00, 0x2F, 0x4F,
]))


class RouterRefusalClaimTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.client = rb.BACnetClient(interface="127.0.0.1", port=0,
                                      broadcast_address="127.0.0.1", apdu_timeout_ms=2000)
        await self.client.__aenter__()
        self.addAsyncCleanup(self.stop)
        self.notifies = False
        self.acknowledged = 0
        self.router = RawPeer(self.route)
        self.addCleanup(self.router.close)
        self.target = rb.RoutedTarget(9, "10", router=self.router.address)

    async def stop(self):
        # The native stop's future needs the running loop.
        await asyncio.wait_for(self.client.stop(), 10)

    def route(self, datagram, source):
        """Refuses a write to network 9, or, with ``notifies``, delivers it
        and refuses the acknowledgment of the notification that crosses it."""
        npdu = datagram[4:]
        if datagram[:2] != b"\x81\x0a" or not npdu[1] & 0x20 or npdu[2:4] != b"\x00\x09":
            return None
        # The APDU type, after DNET, DLEN, DADR and the hop count.
        kind = npdu[6 + npdu[4]] >> 4
        if kind == 0 and self.notifies:
            return [NOTIFICATION]
        if kind == 2:
            self.acknowledged += 1
        return [REJECT] if kind in (0, 2) else None

    async def refused(self, client=None):
        client = client or self.client
        with self.assertRaises(rb.BacnetNetworkRejectError) as caught:
            await asyncio.wait_for(
                client.write_property(self.target, AO_1, PV, rb.PropertyValue.real(1.0)), 10)
        error = caught.exception
        self.assertEqual((error.reason, error.network), (1, 9))
        return error

    async def test_a_lone_write_never_reached_the_device(self):
        error = await self.refused()
        self.assertIs(error.reached_device, False)
        self.assertTrue(str(error).endswith("never reached the device"))

    async def test_a_write_beside_an_acknowledgment_may_have(self):
        self.notifies = True
        error = await self.refused()
        self.assertEqual(self.acknowledged, 1)
        self.assertIsNone(error.reached_device)
        self.assertTrue(str(error).endswith("may have reached the device"))

    async def test_a_write_after_an_unconfirmed_request_may_have(self):
        await self.client.who_is(scope=9)
        self.assertIsNone((await self.refused()).reached_device)

    async def test_a_lone_write_on_an_endpoint_may_have(self):
        async with rb.BipEndpoint(3244, interface="127.0.0.1", port=0,
                                  broadcast_address="127.0.0.1") as endpoint:
            error = await self.refused(await endpoint.client())
        self.assertIsNone(error.reached_device)
        self.assertTrue(str(error).endswith("may have reached the device"))


if __name__ == "__main__":
    unittest.main()
