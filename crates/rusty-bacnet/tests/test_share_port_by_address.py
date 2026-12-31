"""share_port_by_address: devices on two addresses of one host share a port (#1538),
and port 0 opens one on the interface address alone (#3153)."""
import asyncio
import socket
import sys
import unittest

from rusty_bacnet import (
    BACnetClient, BACnetServer, BipEndpoint, ObjectIdentifier, ObjectType,
    PropertyIdentifier as P, PropertyValue as V,
)
from port_retry import rerun_on_lost_port


def two_local_addresses():
    """Two local addresses to bind, or None. Linux answers for all of
    127.0.0.0/8; macOS and Windows pair 127.0.0.1 with the default-route
    address."""
    if sys.platform.startswith("linux"):
        return "127.0.0.2", "127.0.0.3"
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
        try:
            probe.connect(("8.8.8.8", 80))
        except OSError:
            return None
        route = probe.getsockname()[0]
    return None if route.startswith("127.") else ("127.0.0.1", route)


def free_port():
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
        probe.bind(("0.0.0.0", 0))
        return probe.getsockname()[1]


class SharePortByAddressTests(unittest.IsolatedAsyncioTestCase):
    def test_only_b_ip_takes_it(self):
        with self.assertRaises(ValueError):
            BACnetServer(1101, transport="ipv6", share_port_by_address=True)
        with self.assertRaises(ValueError):
            BACnetClient(transport="ipv6", share_port_by_address=True)

    async def test_the_wildcard_interface_refuses_it(self):
        # On port 0 too, so no free port has to be found for it (#3153).
        options = dict(interface="0.0.0.0", port=0, share_port_by_address=True)
        for start in (BACnetServer(1102, **options).start, BipEndpoint(1103, **options).start,
                      BACnetClient(**options).__aenter__):
            with self.subTest(start=start), \
                    self.assertRaisesRegex(Exception, "explicit interface address"):
                await asyncio.wait_for(start(), 10)

    async def test_port_zero_opens_a_port_on_the_interface_alone(self):
        # Each owner gets a port of its own and reports it, and a client on
        # port 0 reads through it. A loopback interface may name itself as
        # its broadcast address.
        options = dict(interface="127.0.0.1", port=0, broadcast_address="127.0.0.1",
                       share_port_by_address=True)
        server = BACnetServer(1120, device_name="Picked 0", **options)
        ports = set()
        await asyncio.wait_for(server.start(), 10)
        try:
            async with BipEndpoint(1121, device_name="Picked 1", **options) as endpoint, \
                    BACnetClient(**options) as client:
                for i, owner in enumerate((server, endpoint)):
                    address = await owner.local_address()
                    ip, port = address.split(":")
                    self.assertEqual(ip, "127.0.0.1")
                    self.assertNotEqual(port, "0")
                    ports.add(port)
                    device = ObjectIdentifier(ObjectType.DEVICE, 1120 + i)
                    name = await asyncio.wait_for(
                        client.read_property(address, device, P.OBJECT_NAME), 10)
                    self.assertEqual(name, V.character_string(f"Picked {i}"))
                    # The port is this owner's on 127.0.0.1, and on Linux free
                    # on the host's other addresses.
                    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as other:
                        with self.assertRaises(OSError):
                            other.bind((ip, int(port)))
                    if sys.platform.startswith("linux"):
                        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as other:
                            other.bind(("127.0.0.2", int(port)))
            self.assertEqual(len(ports), 2)
        finally:
            await asyncio.wait_for(server.stop(), 10)

    async def test_two_servers_share_a_port_and_each_answers_on_its_address(self):
        addresses = two_local_addresses()
        if addresses is None:
            self.skipTest("no second local address to share the port with")
        # The shared port is picked and freed before the servers bind it, and
        # another process can take it in between: a lost port reruns (#2216).
        await rerun_on_lost_port(lambda: self.share_a_port(addresses))

    async def share_a_port(self, addresses):
        port = free_port()
        servers = [
            BACnetServer(1110 + i, device_name=f"Shared {i}", interface=ip, port=port,
                         share_port_by_address=True)
            for i, ip in enumerate(addresses)
        ]
        for server in servers:
            await asyncio.wait_for(server.start(), 10)
        try:
            async with BACnetClient(interface="0.0.0.0", port=0) as client:
                for i, ip in enumerate(addresses):
                    device = ObjectIdentifier(ObjectType.DEVICE, 1110 + i)
                    name = await asyncio.wait_for(
                        client.read_property(f"{ip}:{port}", device, P.OBJECT_NAME), 10)
                    self.assertEqual(name, V.character_string(f"Shared {i}"))
        finally:
            for server in servers:
                await asyncio.wait_for(server.stop(), 10)


if __name__ == "__main__":
    unittest.main()
