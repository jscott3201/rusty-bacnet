"""B/IP node example: one device that both answers and asks, on one socket.

A `BACnetClient` and a `BACnetServer` made apart are two nodes on two sockets.
A `BACnetNode` is one: `node.server` serves its objects and `node.client`
sends its requests, both from the node's one address.

Run with an installed rusty_bacnet build (dev: maturin develop):
    python node_bip.py
"""

import asyncio

from rusty_bacnet import (
    BACnetNode,
    ObjectIdentifier,
    ObjectType,
    PropertyIdentifier,
)


def make_node(device_instance: int, device_name: str, port: int) -> BACnetNode:
    return BACnetNode.bip(
        device_instance,
        device_name=device_name,
        vendor_id=42,
        interface="127.0.0.1",
        port=port,
        broadcast_address="127.255.255.255",
        # By default any peer may write to a node and set its clock, as with
        # BACnetServer(). These two keep its peers to reading.
        mutation_policy="read_only",
        time_sync_policy={"enabled": False},
    )


async def main() -> None:
    first = make_node(1001, "Node A", 47901)
    first.server.add_analog_input(instance=1, name="A-Temp", units=62, present_value=21.5)

    second = make_node(1002, "Node B", 47902)
    second.server.add_analog_input(instance=1, name="B-Temp", units=62, present_value=99.0)

    async with first, second:
        addr_first = await first.local_address()
        addr_second = await second.local_address()
        print(f"first at {addr_first}, second at {addr_second}")

        # Ask in both directions at once, each node through its one socket.
        oid = ObjectIdentifier(ObjectType.ANALOG_INPUT, 1)
        a_reads_b, b_reads_a = await asyncio.gather(
            first.client.read_property(addr_second, oid, PropertyIdentifier.PRESENT_VALUE),
            second.client.read_property(addr_first, oid, PropertyIdentifier.PRESENT_VALUE),
        )
        print(f"first reads second: {a_reads_b.value} ({a_reads_b.tag})")
        print(f"second reads first: {b_reads_a.value} ({b_reads_a.tag})")

        # The Device object says what the constructor was given.
        device_b = ObjectIdentifier(ObjectType.DEVICE, 1002)
        name = await first.client.read_property(
            addr_second, device_b, PropertyIdentifier.OBJECT_NAME
        )
        vendor = await first.client.read_property(
            addr_second, device_b, PropertyIdentifier.VENDOR_IDENTIFIER
        )
        print(f"second device: name={name.value!r} vendor={vendor.value}")

        print(await first.status())

    print("Done: both nodes closed, and their clients and servers with them.")


if __name__ == "__main__":
    asyncio.run(main())
