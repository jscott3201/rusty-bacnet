"""BACnetClient.read_bdt and read_fdt (#2612, #3192): a BBMD's tables read
through a node's own socket, beside its device answering and its client's
other reads, and what a cancelled, abandoned or cut-off read leaves behind,
on a node's client and on a standalone one.

The raw UDP peers (bvll_peer) run in a thread, since Windows' default event
loop has no add_reader.
"""
import asyncio
import struct
import threading
import time
import unittest

import rusty_bacnet as rb
from bvll_peer import RawPeer, bvll
from test_node_routed import answer, finish, request_of

O = rb.ObjectType
P = rb.PropertyIdentifier
NODE = 2615
BBMD = 2616
READ_BDT = b"\x81\x02\x00\x04"
READ_FDT = b"\x81\x06\x00\x04"
# One BDT row, 127.0.0.2:47808 with mask 255.255.255.255, and one FDT entry,
# 127.0.0.9:47808 with TTL 60 and 75 seconds left.
BDT_ACK = bvll(0x03, bytes([127, 0, 0, 2, 0xBA, 0xC0, 255, 255, 255, 255]))
FDT_ACK = bvll(0x07, bytes([127, 0, 0, 9, 0xBA, 0xC0, 0, 60, 0, 75]))
# Each read, its request, an answer and the rows it gives.
READS = (
    ("read_bdt", READ_BDT, BDT_ACK, [("127.0.0.2:47808", "255.255.255.255")]),
    ("read_fdt", READ_FDT, FDT_ACK, [{"address": "127.0.0.9:47808", "ttl": 60,
                                      "seconds_remaining": 75}]),
)


def hold_loop_until(check, seconds=2.0):
    """Wait until `check()` holds, or `seconds` have passed, without letting
    the event loop turn: no done callback runs. Less than a read's own 3 s."""
    deadline = time.monotonic() + seconds
    while not check() and time.monotonic() < deadline:
        time.sleep(0.01)


class NodeBvlcTableTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.node = rb.BACnetNode.bip(NODE, device_name="Scanner", interface="127.0.0.1",
                                      port=0, broadcast_address="127.0.0.1",
                                      apdu_timeout_ms=3000)
        await asyncio.wait_for(self.node.start(), 10)
        self.addAsyncCleanup(finish, self.node.close)
        self.local = await self.node.local_address()

    async def bbmd(self, **options):
        server = rb.BACnetServer.bip(BBMD, interface="127.0.0.1", port=0,
                                     broadcast_address="127.0.0.1", bbmd=rb.Bbmd(**options))
        await asyncio.wait_for(server.start(), 10)
        self.addAsyncCleanup(finish, server.stop)
        return await server.local_address()

    def peer(self, handler):
        peer = RawPeer(handler)
        self.addCleanup(peer.close)
        return peer

    async def test_tables_read_as_the_standalone_client_reads_them(self):
        address = await self.bbmd(bdt=[("127.0.0.2:47808", "255.255.255.0")],
                                  accept_foreign_devices=True, management_acl=["127.0.0.1"])
        async with rb.BACnetClient.bip(interface="127.0.0.1", port=0, broadcast_address="127.0.0.1") as client:
            rows = await asyncio.wait_for(self.node.client.read_bdt(address), 10)
            self.assertIn(("127.0.0.2:47808", "255.255.255.0"), rows)
            self.assertEqual(rows, await client.read_bdt(address))
            self.assertEqual(await self.node.client.read_fdt(address), [])
            await client.register_foreign_device_bvlc(address, 60)
            [entry] = await asyncio.wait_for(self.node.client.read_fdt(address), 10)
            self.assertEqual(set(entry), {"address", "ttl", "seconds_remaining"})
            self.assertEqual(entry["ttl"], 60)
            self.assertEqual([entry], await client.read_fdt(address))

    async def test_a_nak_keeps_its_code_apart_from_silence(self):
        # A node that is no BBMD refuses the table reads.
        plain = rb.BACnetServer.bip(BBMD, interface="127.0.0.1", port=0, broadcast_address="127.0.0.1")
        await asyncio.wait_for(plain.start(), 10)
        self.addAsyncCleanup(finish, plain.stop)
        with self.assertRaises(rb.BacnetBvlcNakError) as caught:
            await asyncio.wait_for(self.node.client.read_bdt(await plain.local_address()), 10)
        self.assertEqual(caught.exception.result_code, 0x0020)
        nak = self.peer(lambda data, source: [bvll(0x00, struct.pack(">H", 0x0040))])
        with self.assertRaises(rb.BacnetBvlcNakError) as caught:
            await asyncio.wait_for(self.node.client.read_fdt(nak.address), 10)
        self.assertEqual(caught.exception.result_code, 0x0040)
        silent = self.peer(lambda data, source: None)
        with self.assertRaises(rb.BacnetTimeoutError) as caught:
            await asyncio.wait_for(self.node.client.read_bdt(silent.address), 10)
        self.assertNotIsInstance(caught.exception, rb.BacnetBvlcNakError)
        [(request, source)] = silent.received
        self.assertEqual(request, READ_BDT)
        self.assertEqual("%s:%d" % source, self.local)

    async def test_one_socket_beside_the_device_and_a_read_in_flight(self):
        held = []

        def handle(datagram, source):
            if datagram[:2] == b"\x81\x0a":  # the client's own read: hold it
                held.append(datagram)
                return None
            if datagram == READ_BDT:
                return [BDT_ACK]
            if datagram == READ_FDT:  # answer, then let the held read finish
                return [FDT_ACK] + [answer(None, None, request_of(read)) for read in held]
            return None

        peer = self.peer(handle)
        ai = rb.ObjectIdentifier(O.ANALOG_INPUT, 1)
        read = asyncio.ensure_future(self.node.client.read_property(peer.address, ai, P.PRESENT_VALUE))
        try:
            async with asyncio.timeout(5):
                while not held:
                    await asyncio.sleep(0.01)
            device = rb.ObjectIdentifier(O.DEVICE, NODE)
            async with rb.BACnetClient.bip(interface="127.0.0.1", port=0, broadcast_address="127.0.0.1") as second:
                names = [second.read_property(self.local, device, P.OBJECT_NAME)
                         for _ in range(10)]
                rows, entries, *names = await asyncio.wait_for(asyncio.gather(
                    self.node.client.read_bdt(peer.address),
                    self.node.client.read_fdt(peer.address), *names), 10)
            self.assertEqual(rows, [("127.0.0.2:47808", "255.255.255.255")])
            self.assertEqual(entries, [{"address": "127.0.0.9:47808", "ttl": 60,
                                        "seconds_remaining": 75}])
            self.assertEqual(names, [rb.PropertyValue.character_string("Scanner")] * 10)
            self.assertEqual(await asyncio.wait_for(read, 5), rb.PropertyValue.unsigned(0))
        finally:
            if not read.done():
                read.cancel()
            await asyncio.gather(read, return_exceptions=True)
        # The read and both table requests left from the node's one socket.
        tables = sorted(data for data, _ in peer.received if data[:2] != b"\x81\x0a")
        self.assertEqual(tables, [READ_BDT, READ_FDT])
        self.assertEqual({"%s:%d" % source for _, source in peer.received}, {self.local})
        self.assertEqual(len(peer.received), 3)
        self.assertEqual((await self.node.status())["active_leases"], 0)

    async def test_close_during_a_read_fails_it_as_a_read_after_close(self):
        for name, request, _, _ in READS:
            with self.subTest(method=name):
                silent = self.peer(lambda data, source: None)
                table = getattr(self.node.client, name)
                read = asyncio.ensure_future(table(silent.address))
                async with asyncio.timeout(5):
                    while not silent.received:
                        await asyncio.sleep(0.01)
                self.assertEqual(silent.received[0][0], request)
                # close() doesn't wait for the read's answer.
                await asyncio.wait_for(self.node.close(), 2)
                with self.assertRaisesRegex(RuntimeError, "the node is not running") as caught:
                    await asyncio.wait_for(read, 2)
                # As a read after close (#2819): the node starts again.
                self.assertIsInstance(caught.exception, rb.BacnetStateError)
                self.assertEqual(caught.exception.state, "not_running")
                with self.assertRaises(rb.BacnetStateError) as after:
                    await table(silent.address)
                self.assertEqual(str(caught.exception), str(after.exception))
                await asyncio.wait_for(self.node.start(), 10)

    async def test_a_cancelled_read_frees_its_slot_at_once(self):
        for name, request, ack, rows in READS:
            with self.subTest(method=name):
                answered = []

                def handle(datagram, source):
                    answered.append(datagram)
                    # The first request goes unanswered; the next one is answered.
                    return [ack] if len(answered) > 1 else None

                peer = self.peer(handle)
                read = getattr(self.node.client, name)
                first = asyncio.ensure_future(read(peer.address))
                async with asyncio.timeout(5):
                    while not answered:
                        await asyncio.sleep(0.01)
                # While it is wanted, the same read beside it is refused.
                with self.assertRaisesRegex(rb.BacnetError, "in flight"):
                    await asyncio.wait_for(read(peer.address), 5)
                first.cancel()
                # The same read to the same BBMD again, in the same turn as
                # the cancel: it goes out, not refused as in flight.
                again = read(peer.address)
                hold_loop_until(lambda: len(answered) == 2)
                self.assertEqual(len(answered), 2)
                self.assertEqual(await asyncio.wait_for(again, 2), rows)
                await asyncio.gather(first, return_exceptions=True)
                self.assertTrue(first.cancelled())
                self.assertEqual(answered, [request, request])

    async def test_a_read_started_while_the_last_result_is_queued_is_kept(self):
        # The BBMD answers the first and third requests only.
        plan, answered = [True, False, True], []

        def handle(datagram, source):
            answered.append(datagram)
            return [BDT_ACK] if plan[len(answered) - 1] else None

        peer = self.peer(handle)
        rows = [("127.0.0.2:47808", "255.255.255.255")]
        # Rust queues a result on the loop through this call.
        loop, queued = asyncio.get_running_loop(), threading.Event()
        call_soon = loop.call_soon_threadsafe

        def queue(*args, **kwargs):
            handle = call_soon(*args, **kwargs)
            queued.set()
            return handle

        loop.call_soon_threadsafe = queue
        # The loop doesn't turn from here until the third read: the first
        # read goes out and is answered in Rust, and its result waits on the
        # loop, its future not done yet.
        first = self.node.client.read_bdt(peer.address)
        self.assertTrue(queued.wait(2), "the first read's result")
        self.assertEqual(len(answered), 1)
        self.assertFalse(first.done())
        second = self.node.client.read_bdt(peer.address)
        hold_loop_until(lambda: len(answered) == 2)  # it goes out unanswered
        self.assertEqual(len(answered), 2)
        second.cancel()
        # In the same turn: the second read is kept beside the first, so
        # this one gives it up and goes out.
        third = self.node.client.read_bdt(peer.address)
        self.assertEqual(await asyncio.wait_for(third, 5), rows)
        self.assertEqual(await asyncio.wait_for(first, 5), rows)
        self.assertEqual(answered, [READ_BDT] * 3)

    async def test_bad_arguments_and_lifecycle(self):
        for name in ("read_bdt", "read_fdt"):
            method = getattr(self.node.client, name)
            for bad in ("not an address", "0.0.0.0:47808", "127.0.0.1:0", "255.255.255.255"):
                with self.subTest(method=name, address=bad), self.assertRaises(ValueError):
                    method(bad)
        unstarted = rb.BACnetNode.bip(NODE, interface="127.0.0.1", port=0,
                                      broadcast_address="127.0.0.1")
        await self.node.close()
        for owner in (unstarted, self.node):
            for name in ("read_bdt", "read_fdt"):
                with self.subTest(method=name), \
                        self.assertRaisesRegex(RuntimeError, "not running") as caught:
                    await getattr(owner.client, name)("127.0.0.1:47808")
                self.assertIsInstance(caught.exception, rb.BacnetStateError)
                self.assertEqual(caught.exception.state, "not_running")


class StandaloneTableReadTests(unittest.IsolatedAsyncioTestCase):
    def peer(self, handler):
        peer = RawPeer(handler)
        self.addCleanup(peer.close)
        return peer

    async def client(self):
        client = rb.BACnetClient.bip(interface="127.0.0.1", port=0, broadcast_address="127.0.0.1")
        await client.__aenter__()
        self.addAsyncCleanup(finish, client.stop)
        return client

    async def test_a_cancelled_read_frees_its_slot_at_once(self):
        for name, request, ack, rows in READS:
            with self.subTest(method=name):
                answered = []

                def handle(datagram, source):
                    answered.append(datagram)
                    # The first request goes unanswered; the next one is answered.
                    return [ack] if len(answered) > 1 else None

                peer = self.peer(handle)
                read = getattr(await self.client(), name)
                first = asyncio.ensure_future(read(peer.address))
                async with asyncio.timeout(5):
                    while not answered:
                        await asyncio.sleep(0.01)
                with self.assertRaisesRegex(rb.BacnetError, "in flight"):
                    await asyncio.wait_for(read(peer.address), 5)
                first.cancel()
                again = read(peer.address)  # in the same turn as the cancel
                self.assertEqual(await asyncio.wait_for(again, 2), rows)
                await asyncio.gather(first, return_exceptions=True)
                self.assertTrue(first.cancelled())
                self.assertEqual(answered, [request] * 2)


class TableReadAcrossLoopsTests(unittest.TestCase):
    def test_a_read_left_on_a_closed_loop_hides_no_later_read(self):
        """A read whose future is never awaited, on a loop that then closes,
        can never complete: the next read gives it up and goes out."""
        # Unanswered: the left-over read, then the cancelled one.
        plan, answered = [False, True, False, True], []

        def handle(datagram, source):
            answered.append(datagram)
            return [BDT_ACK] if plan[len(answered) - 1] else None

        peer = RawPeer(handle)
        self.addCleanup(peer.close)
        node = rb.BACnetNode.bip(NODE + 3, interface="127.0.0.1", port=0,
                                 broadcast_address="127.0.0.1", apdu_timeout_ms=3000)
        rows = [("127.0.0.2:47808", "255.255.255.255")]

        async def leave_one():
            await node.start()
            node.client.read_bdt(peer.address)  # never awaited
            async with asyncio.timeout(5):
                while not answered:
                    await asyncio.sleep(0.01)

        async def read_again():
            try:
                # Within the left-over read's 3 seconds: still in flight in Rust.
                self.assertEqual(await asyncio.wait_for(node.client.read_bdt(peer.address), 2), rows)
                cancelled = node.client.read_bdt(peer.address)
                async with asyncio.timeout(5):
                    while len(answered) < 3:
                        await asyncio.sleep(0.01)
                cancelled.cancel()
                again = node.client.read_bdt(peer.address)  # in the same turn
                self.assertEqual(await asyncio.wait_for(again, 2), rows)
            finally:
                await node.close()

        first = asyncio.new_event_loop()
        try:
            first.run_until_complete(leave_one())
        finally:
            first.close()
        second = asyncio.new_event_loop()
        try:
            second.run_until_complete(read_again())
        finally:
            second.close()
        self.assertEqual(answered, [READ_BDT] * 4)


if __name__ == "__main__":
    unittest.main()
