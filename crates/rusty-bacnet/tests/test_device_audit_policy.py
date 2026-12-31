"""The Device serves Audit_Level and Auditable_Operations beside its Audit
recipient, from configure_audit_recipient's keywords (#2960)."""
import unittest

import rusty_bacnet as rb

P = rb.PropertyIdentifier
RECIPIENT = {
    "kind": "device",
    "object_identifier": rb.ObjectIdentifier(rb.ObjectType.DEVICE, 8140),
}


def target_audit_server(instance):
    server = rb.BACnetServer.bip(instance, interface="127.0.0.1", port=0)
    server.add_audit_reporter(1, "reporter")
    server.configure_audit_reporters([
        {"instance": 1, "audit_level": "audit_all", "auditable_operations": 0,
         "issue_confirmed_notifications": False}
    ])
    return server


class DeviceAuditPolicyTests(unittest.IsolatedAsyncioTestCase):
    def test_invalid_keywords_are_refused(self):
        server = target_audit_server(8141)
        for option in ({"audit_level": "invalid"}, {"auditable_operations": 1 << 16},
                       {"auditable_operations": True}, {"auditable_operations": -1}):
            with self.subTest(option=option):
                with self.assertRaises((ValueError, TypeError, OverflowError)):
                    server.configure_audit_recipient(RECIPIENT, **option)
        with self.assertRaises(TypeError):
            server.configure_audit_recipient(RECIPIENT, audit_priority_filter=0)

    async def test_the_device_serves_its_policy_beside_the_recipient(self):
        # Left out: DEFAULT, and every operation but READ, NOTIFICATION and
        # SUBSCRIPTION (bits 0, 11 and 12 clear).
        cases = [
            ({}, rb.PropertyValue.enumerated(3), rb.PropertyValue.bit_string(0, b"\x7f\xe7")),
            ({"audit_level": "audit_config", "auditable_operations": 2},
             rb.PropertyValue.enumerated(2), rb.PropertyValue.bit_string(6, b"\x40")),
        ]
        for instance, (keywords, level, operations) in enumerate(cases, start=8142):
            with self.subTest(keywords=keywords):
                server = target_audit_server(instance)
                server.configure_audit_recipient(RECIPIENT, **keywords)
                await server.start()
                try:
                    address = await server.local_address()
                    device = rb.ObjectIdentifier(rb.ObjectType.DEVICE, instance)
                    async with rb.BACnetClient.bip(interface="127.0.0.1", port=0,
                                                   apdu_timeout_ms=1000) as client:
                        self.assertEqual(
                            await client.read_property(address, device, P.AUDIT_LEVEL), level)
                        self.assertEqual(
                            await client.read_property(address, device, P.AUDITABLE_OPERATIONS),
                            operations)
                finally:
                    await server.stop()

    async def test_a_device_without_target_audit_serves_neither(self):
        server = rb.BACnetServer.bip(8145, interface="127.0.0.1", port=0)
        await server.start()
        try:
            address = await server.local_address()
            device = rb.ObjectIdentifier(rb.ObjectType.DEVICE, 8145)
            async with rb.BACnetClient.bip(interface="127.0.0.1", port=0,
                                           apdu_timeout_ms=1000) as client:
                for prop in (P.AUDIT_LEVEL, P.AUDITABLE_OPERATIONS):
                    with self.subTest(property=prop):
                        with self.assertRaises(rb.BacnetProtocolError) as caught:
                            await client.read_property(address, device, prop)
                        self.assertEqual(caught.exception.error_code,
                                         rb.ErrorCode.UNKNOWN_PROPERTY.to_raw())
        finally:
            await server.stop()


if __name__ == "__main__":
    unittest.main()
