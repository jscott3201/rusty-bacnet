"""A BACnetClient whose discovery table is full (#3248): 4,096 addresses.

``add_device`` for a new address raises instead of storing nothing in
silence, and refreshes an address the table holds. A call by a local
address needs no row there. One to a station behind a router whose router
isn't named needs its row, since that names the router: with no room for the
station's answer it raises BacnetLookupError with the full table as the
cause, and works with the router named, or once there is room.

The client is a foreign device of a raw BBMD that is also the router, as in
``test_endpoint_routed``, so its broadcasts can be read and answered.
"""
import asyncio
import unittest

import rusty_bacnet as rb
from bvll_peer import RawPeer, bvll
from test_bip_modes import accepted_registration
from test_endpoint_routed import AI_1, FAR, P, answer, finish, i_am, request_of

FULL = 4096


def filler(n):
    """The MAC of row ``n``, four octets, which no B/IP station has."""
    return ":".join(f"{octet:02x}" for octet in n.to_bytes(4, "big"))


class FullTableTests(unittest.IsolatedAsyncioTestCase):
    STATION = b"\x0a"
    POLLS = "polled: the watch's settings poll every point"

    async def asyncSetUp(self):
        self.who_is = []
        self.reads = 0

        def handle(datagram, source):
            if datagram[:2] == b"\x81\x05":  # Register-Foreign-Device: accept
                return [bvll(0x00, b"\x00\x00")]
            if datagram[:2] == b"\x81\x09":  # a broadcast: answer a Who-Is to 5
                request = request_of(datagram, 0x09)
                if request["dnet"] == 5 and request["apdu"][:2] == b"\x10\x08":
                    self.who_is.append(request)
                    return [i_am(5, self.STATION, FAR)]
                return None
            if datagram[:2] != b"\x81\x0a":
                return None
            request = request_of(datagram)
            self.reads += request["dnet"] == 5
            reply = answer(request["dnet"], request["dadr"], request, value=7)
            return reply and [reply]

        self.peer = RawPeer(handle)
        self.addCleanup(self.peer.close)
        self.client = rb.BACnetClient(
            interface="127.0.0.1", port=0, broadcast_address="127.0.0.1", apdu_timeout_ms=2000,
            foreign_device=rb.ForeignDevice(self.peer.address, ttl=60))
        await self.client.__aenter__()
        self.addAsyncCleanup(finish, self.client.stop)
        await accepted_registration(self.client)
        await self.fill()

    async def fill(self):
        for n in range(FULL):
            await self.client.add_device(n, filler(n))

    async def rows(self):
        return {bytes(row.source_address or row.mac_address): row.object_identifier.instance
                for row in await self.client.discovered_devices()}

    async def test_add_device_says_that_it_stored_nothing(self):
        before = await self.rows()
        self.assertEqual(len(before), FULL)
        with self.assertRaisesRegex(rb.BacnetError, "discovery table is full") as caught:
            await self.client.add_device(FAR, self.peer.address)
        self.assertIs(type(caught.exception), rb.BacnetError)
        self.assertIn("4096 addresses", str(caught.exception))
        self.assertEqual(await self.rows(), before)
        # An address the table holds takes the device named now.
        await self.client.add_device(FAR, filler(7))
        after = await self.rows()
        self.assertEqual(after, before | {(7).to_bytes(4, "big"): FAR})

    async def test_a_local_address_needs_no_row(self):
        async with asyncio.timeout(10):
            value = await self.client.read_property(self.peer.address, AI_1, P.PRESENT_VALUE)
            self.assertEqual(value, rb.PropertyValue.unsigned(7))
            device = await self.client.device(self.peer.address)
            self.assertIsNone(device.instance)
            self.assertEqual((await device.read("ai:1")).data, 7)
        self.assertEqual((len(await self.rows()), self.who_is), (FULL, []))

    async def test_a_station_behind_a_router_names_the_full_table(self):
        target = rb.RoutedTarget(5, self.STATION)

        async def read(to):
            return await self.client.read_property(to, AI_1, P.PRESENT_VALUE)

        async with asyncio.timeout(20):
            results = await asyncio.gather(
                read(target), self.client.device("5:0x0a"),
                self.client.device((5, self.STATION)), return_exceptions=True)
            # It is asked for no more while the table stays full.
            asked = len(self.who_is)
            self.assertEqual(asked, 6)
            results += await asyncio.gather(read(target), return_exceptions=True)
            self.assertEqual(len(self.who_is), asked)
        for error in results:
            with self.subTest(error=error):
                self.assertIs(type(error), rb.BacnetLookupError)
                self.assertRegex(str(error), "discovery table.* is full")
                self.assertEqual(error.target.lower(), "5:0x0a")
                self.assertIsNone(error.instance)
        for error in (results[0], results[-1]):
            self.assertIn("router=", str(error))

        # Named with its router, the station needs no row.
        async with asyncio.timeout(10):
            through = rb.RoutedTarget(5, self.STATION, router=self.peer.address)
            self.assertEqual(await read(through), rb.PropertyValue.unsigned(7))
            self.assertEqual(len(await self.rows()), FULL)
            # With room again the next call asks at once, and finds it.
            await self.client.clear_devices()
            self.assertEqual(await read(target), rb.PropertyValue.unsigned(7))
            self.assertEqual(len(self.who_is), asked + 1)

    async def test_the_builtin_lookup_error_catches_each_way_in(self):
        # A handle made while the table had room, its row gone since.
        await self.client.clear_devices()
        handle = await self.client.device("5:0x0a")
        await self.client.clear_devices()
        await self.fill()

        async def first_point():
            return await anext(await handle.points(["ai:1"]))

        # Before any other lookup, so no miss is remembered: the first read
        # asks the station and then its network, and the others join it.
        target = rb.RoutedTarget(5, self.STATION)
        asked = len(self.who_is)
        async with asyncio.timeout(20):
            joined = await asyncio.gather(*(
                self.client.read_property(target, AI_1, P.PRESENT_VALUE) for _ in range(3)),
                return_exceptions=True)
        self.assertEqual(len(self.who_is), asked + 2)
        for error in joined:
            with self.subTest(way="RoutedTarget, asking or joined", error=error):
                self.assertIsInstance(error, LookupError)
                self.assertIs(type(error), rb.BacnetLookupError)
                self.assertRegex(str(error), "table is full, or was during the lookup")

        ways = {
            "device()": lambda: self.client.device("5:0x0a"),
            "RoutedTarget, not asked again": lambda: self.client.read_property_multiple(
                target, [(AI_1, [(P.PRESENT_VALUE, None)])]),
            "a handle's read": lambda: handle.read("ai:1"),
            "a handle's bulk read": lambda: handle.read_many(["ai:1 pv"]),
            "a handle's inventory": lambda: handle.inventory(),
            "a handle's points": first_point,
            "a handle's write": lambda: handle.write("av:1", "present-value", 1.0),
        }
        for name, call in ways.items():
            with self.subTest(way=name):
                try:
                    async with asyncio.timeout(20):
                        await call()
                except LookupError as error:
                    self.assertIs(type(error), rb.BacnetLookupError)
                    self.assertRegex(str(error), "discovery table.* is full")
                else:
                    self.fail("it found the station")

    async def test_a_watch_says_that_the_table_is_full(self):
        # A handle made while the table had room, its row gone since.
        await self.client.clear_devices()
        handle = await self.client.device("5:0x0a")
        await self.client.clear_devices()
        await self.fill()

        async def noted(watch, full):
            """The next update of a point not found whose note names the
            full table, or doesn't."""
            async for update in watch:
                if update.state == "unreachable" and ("is full" in update.note) == full:
                    return update

        async def unreachable(watch):
            async for update in watch:
                if update.state == "unreachable":
                    return update

        async def read(watch):
            """The reason and the note of the next update of the point polled
            and read."""
            async for update in watch:
                if update.state == "polled":
                    return update.why.kind, update.note

        # The station is looked for after 1, 2 and 4 seconds. The peer takes no
        # subscription, so none is asked for.
        polled = await handle.watch(["ai:1"], poll_interval_ms=1_000, subscribe=False)
        async with asyncio.timeout(20), polled as watch:
            updates = [await noted(watch, True)]
            # Room again, and the station still not found.
            await self.client.clear_devices()
            updates.append(await noted(watch, False))
            for update in updates:
                self.assertIn("no route to 5:0x0A", update.note)
                self.assertEqual((update.why.kind, update.why.error), ("missing", None))
            self.assertEqual(str(updates[0].why), str(updates[1].why))
            # Found again, so there is nothing to say of the way there: the
            # note is the one of the reason.
            await self.client.device("5:0x0a")
            self.assertEqual(await read(watch), ("poll-only", self.POLLS))
            # The client forgets the way while the point is live. The watch
            # keeps it, so the point is polled on, and nothing asks for the
            # station again.
            await self.client.clear_devices()
            asked, read_by_now = len(self.who_is), self.reads
            gone = asyncio.create_task(unreachable(watch))
            while self.reads < read_by_now + 3:
                await asyncio.sleep(0.05)
            self.assertFalse(gone.done())
            gone.cancel()
            self.assertEqual((await self.rows(), len(self.who_is)), ({}, asked))

    async def test_a_silent_station_is_called_silent_in_a_full_table(self):
        # Nothing on network 6 answers, so no I-Am was dropped: the table
        # isn't named, at once or while the client asks no more.
        for _ in range(2):
            async with asyncio.timeout(20):
                with self.assertRaisesRegex(rb.BacnetLookupError, "answered neither") as caught:
                    await self.client.read_property(
                        rb.RoutedTarget(6, self.STATION), AI_1, P.PRESENT_VALUE)
            self.assertNotIn("discovery table", str(caught.exception))


class UnsentWhoIsTests(unittest.IsolatedAsyncioTestCase):
    """A lookup whose own Who-Is the link refuses for want of room raises
    the link's error: the discovery table has nothing to do with it, and no
    station was asked in vain."""
    REFUSED = "no room to hold a broadcast until registration"

    async def test_a_refused_who_is_is_not_called_a_dropped_answer(self):
        # A foreign device whose BBMD's name never resolves holds its first
        # broadcasts for good, and refuses the ones past its room for them.
        client = rb.BACnetClient(
            interface="127.0.0.1", port=0, broadcast_address="127.0.0.1",
            foreign_device=rb.ForeignDevice("bbmd.invalid", ttl=60))
        await client.__aenter__()
        self.addAsyncCleanup(finish, client.stop)
        target = rb.RoutedTarget(5, b"\x0a")

        def read():
            return client.read_property(target, AI_1, P.PRESENT_VALUE)

        async with asyncio.timeout(20):
            # One of these holds the lookup's Who-Is to the station and the
            # others join it. Its second, to the network, comes three seconds
            # later and finds no room; those that joined then ask themselves.
            joined = asyncio.gather(read(), read(), read(), return_exceptions=True)
            await asyncio.sleep(0.5)
            with self.assertRaisesRegex(rb.BacnetError, self.REFUSED):
                for _ in range(64):
                    await client.who_is()
            results = await joined
            results += await asyncio.gather(
                read(), client.device("5:0x0a"), client.device((5, b"\x0a")),
                return_exceptions=True)
        self.assertEqual(await client.discovered_devices(), [])
        for error in results:
            with self.subTest(error=error):
                self.assertIs(type(error), rb.BacnetError)
                self.assertNotIsInstance(error, LookupError)
                self.assertIn(self.REFUSED, str(error))
                self.assertNotIn("discovery table", str(error))


if __name__ == "__main__":
    unittest.main()
