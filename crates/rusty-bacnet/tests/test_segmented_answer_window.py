"""The acknowledgements of a segmented answer (#3256).

A raw B/IP peer answers a ReadProperty in segments as a device does: the
first alone, proposing a window of four, then a window at a time, each once
the one before is acknowledged. It repeats nothing, so a client that left it
waiting would fail the read.
"""
import asyncio
import unittest

import rusty_bacnet as rb
from bvll_peer import RawPeer, bvll, recorded

AI_1 = rb.ObjectIdentifier(rb.ObjectType.ANALOG_INPUT, 1)
NAME = "a name that takes ten segments of seven octets, no more"
WINDOW = 4
# The ReadProperty-ACK of AI-1's Object_Name.
ANSWER = (b"\x0c\x00\x00\x00\x01\x19\x4d\x3e\x75" + bytes([1 + len(NAME), 0])
          + NAME.encode() + b"\x3f")
PARTS = [ANSWER[at:at + 7] for at in range(0, len(ANSWER), 7)]


class SegmentedAnswerWindowTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.acknowledged = []
        self.peer = RawPeer(self.answer)
        self.addCleanup(self.peer.close)

    def answer(self, datagram, source):
        if datagram[:2] != b"\x81\x0a":
            return None
        apdu = datagram[6:]  # after the BVLL header and a two-octet NPCI
        kind = apdu[0] >> 4
        if kind == 0:  # the Confirmed-Request
            return self.segments(apdu[2], 0, 1)
        if kind == 4:  # a Segment-ACK
            self.acknowledged.append((apdu[2], apdu[3]))
            return self.segments(apdu[1], apdu[2] + 1, apdu[3])
        return None

    @staticmethod
    def segments(invoke, first, window):
        last = len(PARTS) - 1
        return [
            bvll(0x0A, bytes([0x01, 0x00, 0x3C if at < last else 0x38, invoke, at, WINDOW, 12])
                 + PARTS[at])
            for at in range(first, min(first + window, len(PARTS)))
        ]

    async def test_the_first_segment_is_acknowledged_at_once(self):
        self.assertEqual(len(PARTS), 10)
        async with rb.BACnetClient.bip(interface="127.0.0.1", port=0,
                                       apdu_timeout_ms=2000) as client:
            name = await asyncio.wait_for(
                client.read_property(self.peer.address, AI_1,
                                     rb.PropertyIdentifier.OBJECT_NAME), 30)
        self.assertEqual(name.value, NAME)
        await recorded(lambda: len(self.acknowledged) >= 4)
        self.assertEqual(self.acknowledged, [(at, WINDOW) for at in (0, 4, 8, 9)])


if __name__ == "__main__":
    unittest.main()
