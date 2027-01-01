r"""BACnet/SC (Secure Connect) example.

Demonstrates:
- Running a BACnet/SC Hub (TLS WebSocket relay)
- Connecting a server to the hub
- Connecting a client to the hub
- Reading and writing properties via VMAC addressing

Prerequisites:
    Provision a distinct UUID for each node and hub-hosting device before first
    deployment and store it durably for that device's lifetime. Set
    SC_HUB_DEVICE_UUID, SC_SERVER_DEVICE_UUID and
    SC_CLIENT_DEVICE_UUID from those stored values (UUID text). This example only
    parses them; it never generates or persists identity. Do not share UUIDs or
    generate a new one on each start. See docs/python-api.md#sc-device-uuid-migration.

    Generate TLS certificates first, in a private directory (the hub's must
    name the host in its URL, localhost here):
        openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes \
            -days 365 -subj "/CN=BACnet CA" \
            -addext "basicConstraints=critical,CA:TRUE" \
            -addext "keyUsage=critical,keyCertSign,cRLSign" \
            -keyout ca-key.pem -out ca-cert.pem
        printf '%s\n' "basicConstraints=critical,CA:FALSE" \
            "keyUsage=critical,digitalSignature" \
            "extendedKeyUsage=serverAuth,clientAuth" \
            "subjectAltName=DNS:localhost,IP:127.0.0.1" > leaf.ext
        for name in hub server client; do
            openssl req -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes \
                -subj "/CN=$name" -keyout $name-key.pem -out $name.csr
            openssl x509 -req -in $name.csr -CA ca-cert.pem -CAkey ca-key.pem \
                -CAcreateserial -days 365 -extfile leaf.ext -out $name-cert.pem
        done
"""

import asyncio
import os
from uuid import UUID

from rusty_bacnet import (
    BACnetClient,
    BACnetServer,
    ObjectIdentifier,
    ObjectType,
    PropertyIdentifier,
    PropertyValue,
    ScHub,
)


async def main():
    hub_uuid = UUID(os.environ["SC_HUB_DEVICE_UUID"]).bytes
    server_uuid = UUID(os.environ["SC_SERVER_DEVICE_UUID"]).bytes
    client_uuid = UUID(os.environ["SC_CLIENT_DEVICE_UUID"]).bytes
    # 1. Start the SC Hub
    hub = ScHub(
        listen="127.0.0.1:0",
        cert="hub-cert.pem",
        key="hub-key.pem",
        vmac=b"\xff\x00\x00\x00\x00\x01",
        ca_cert="ca-cert.pem",  # enable mTLS
        device_uuid=hub_uuid,
    )
    await hub.start()
    hub_url = await hub.url()
    print(f"SC Hub running at {hub_url}")

    # 2. Start a server connected to the hub
    server = BACnetServer.sc(
        device_instance=2000,
        device_name="Secure Device",
        hub=hub_url,
        vmac=b"\x00\x01\x02\x03\x04\x05",
        device_uuid=server_uuid,
        ca_cert="ca-cert.pem",
        client_cert="server-cert.pem",
        client_key="server-key.pem",
    )
    server.add_analog_input(instance=1, name="Secure Temp", units=62, present_value=68.5)
    server.add_analog_output(instance=1, name="Damper Position", units=98)
    await server.start()
    print("Server connected to hub")

    # 3. Connect a client to the same hub
    async with BACnetClient.sc(
        hub=hub_url,
        vmac=b"\x00\x02\x03\x04\x05\x06",
        device_uuid=client_uuid,
        ca_cert="ca-cert.pem",
        client_cert="client-cert.pem",
        client_key="client-key.pem",
    ) as client:
        # Observe this accepted Hub connection; no additional handshake.
        peer = await client.sc_peer_info()
        if peer is not None:
            print(f"Hub connection {peer.connection_id}: {peer.handshake_kind}")
            print(f"Hub leaf SHA-256: {peer.leaf_sha256.hex()}")
            # This certificate does not identify the server relayed by the Hub.

        # Address the server by its VMAC (hex-colon notation)
        server_vmac = "00:01:02:03:04:05"

        # Read a property over SC
        value = await client.read_property(
            server_vmac,
            ObjectIdentifier(ObjectType.ANALOG_INPUT, 1),
            PropertyIdentifier.PRESENT_VALUE,
        )
        print(f"\nSecure read: {value.value} °F")

        # Command the output (an input's Present_Value is read-only), read back
        await client.write_property(
            server_vmac,
            ObjectIdentifier(ObjectType.ANALOG_OUTPUT, 1),
            PropertyIdentifier.PRESENT_VALUE,
            PropertyValue.real(65.0),
            priority=8,
        )
        value = await client.read_property(
            server_vmac,
            ObjectIdentifier(ObjectType.ANALOG_OUTPUT, 1),
            PropertyIdentifier.PRESENT_VALUE,
        )
        print(f"After write: {value.value} %")

        # Read multiple
        results = await client.read_property_multiple(
            server_vmac,
            [
                (
                    ObjectIdentifier(ObjectType.ANALOG_INPUT, 1),
                    [
                        (PropertyIdentifier.PRESENT_VALUE, None),
                        (PropertyIdentifier.OBJECT_NAME, None),
                    ],
                ),
            ],
        )
        for obj in results:
            for prop in obj["results"]:
                if prop["value"]:
                    print(f"  {prop['property_id']!r}: {prop['value'].value}")

    await server.stop()
    print(await hub.status())
    print(await hub.shutdown_gracefully())  # "graceful" (no peers left) or "forced"
    print("\nAll stopped.")


if __name__ == "__main__":
    asyncio.run(main())
