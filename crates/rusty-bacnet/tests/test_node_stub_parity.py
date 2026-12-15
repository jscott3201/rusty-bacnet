"""Stub parity for ``BACnetNode`` (#2617), beside the endpoint classes' own.

The installed stub's constructors list the runtime's keywords, of the same
kinds, in the same order; both constructors share every keyword but their
link's; the server keywords are ``BACnetServer``'s non-link ones and the
client keywords ``BACnetClient``'s; the methods and properties are those
the design note gives the node.
"""

from __future__ import annotations

import ast
import inspect
import unittest

from rusty_bacnet import BACnetClient, BACnetNode, BACnetServer
from test_endpoint_stub_parity import (
    installed_stub, runtime_arg_kinds, stub_arg_kinds, stub_classes, stub_method,
)

LINKS = {
    "bip": ["interface", "port", "broadcast_address", "share_port_by_address",
            "share_wildcard_port", "bbmd", "foreign_device", "multicast"],
    "ipv6": ["interface", "port", "share_wildcard_port", "foreign_device"],
}
DEVICE = ["device_name", "vendor_id", "device_uuid", "network_number",
          "network_port_instance", "registered_network_port", "max_apdu",
          "segmentation_supported", "apdu_timeout_ms", "apdu_retries",
          "apdu_segment_timeout_ms", "min_request_interval_ms", "queue_capacity",
          "protocol_revision", "device_storage_path", "source_audit_reporter",
          "audit_recipient", "audit_device_bindings"]
CLIENT = ["write_policy", "resolve_scope", "accept_complex_ack_for_simple_services",
          "watch_lifetime_ms", "watch_poll_interval_ms", "watch_subscribe"]
# BACnetServer's keywords that pick its link or describe its Device.
SERVER_NOT_SHARED = {
    "device_instance", "device_name", "interface", "port", "broadcast_address",
    "transport", "ipv6_interface", "serial_port", "registered_network_port",
    "device_storage_path", "share_port_by_address", "share_wildcard_port",
    "segmentation_supported", "apdu_segment_timeout_ms", "bbmd", "foreign_device",
    "multicast", "router", "protocol_revision",
}


def shared(parameters: list[str]) -> list[str]:
    """`parameters` past the link's keywords and `silent`."""
    return parameters[parameters.index("silent") + 1:]


class NodeStubParityTests(unittest.TestCase):
    def test_the_constructors_match_the_stub(self):
        classes = stub_classes(installed_stub())
        self.assertIn("NodeStatus", classes)
        for name, link in LINKS.items():
            with self.subTest(constructor=name):
                constructor = getattr(BACnetNode, name)
                runtime = list(inspect.signature(constructor).parameters)
                self.assertEqual(runtime[:2 + len(link)], ["device_instance", *link, "silent"])
                method = stub_method(classes["BACnetNode"], name)
                self.assertTrue(any(isinstance(decorator, ast.Name) and decorator.id == "classmethod"
                                    for decorator in method.decorator_list))
                self.assertEqual(runtime_arg_kinds(constructor), stub_arg_kinds(method))
                # Every keyword but device_instance is keyword-only.
                kinds = dict(runtime_arg_kinds(constructor))
                self.assertEqual(kinds.pop("device_instance"),
                                 inspect.Parameter.POSITIONAL_OR_KEYWORD)
                self.assertEqual(set(kinds.values()), {inspect.Parameter.KEYWORD_ONLY})

    def test_the_constructors_share_every_group_but_the_link(self):
        bip, ipv6 = (shared(list(inspect.signature(getattr(BACnetNode, name)).parameters))
                     for name in LINKS)
        self.assertEqual(bip, ipv6)
        self.assertEqual(bip[:len(DEVICE)], DEVICE)
        self.assertEqual(bip[-len(CLIENT):], CLIENT)
        server = bip[len(DEVICE):-len(CLIENT)]
        expected = [name for name in inspect.signature(BACnetServer).parameters
                    if name not in SERVER_NOT_SHARED and not name.startswith(("sc_", "mstp_"))]
        self.assertEqual(sorted(server), sorted(expected))
        # The client keywords are BACnetClient's, with its defaults.
        client = inspect.signature(BACnetClient).parameters
        node = inspect.signature(BACnetNode.bip).parameters
        for keyword in CLIENT:
            with self.subTest(keyword=keyword):
                self.assertEqual(node[keyword].default, client[keyword].default)

    def test_the_endpoint_names_are_not_taken(self):
        for name in LINKS:
            parameters = inspect.signature(getattr(BACnetNode, name)).parameters
            for gone in ("segmentation", "read_work_limit", "sc_hub", "ipv6_interface"):
                with self.subTest(constructor=name, keyword=gone):
                    self.assertNotIn(gone, parameters)

    def test_methods_and_properties_match_the_stub(self):
        node = stub_classes(installed_stub())["BACnetNode"]
        for name in ("start", "close", "local_address", "status", "broadcast_i_am"):
            with self.subTest(method=name):
                self.assertTrue(callable(getattr(BACnetNode, name)))
                method = stub_method(node, name)
                self.assertEqual(ast.unparse(method.returns.value), "Awaitable")
        for name in ("client", "server", "device_instance", "vendor_id", "protocol_revision"):
            with self.subTest(property=name):
                self.assertIsInstance(inspect.getattr_static(BACnetNode, name),
                                      type(inspect.getattr_static(BACnetNode, "client")))
                method = stub_method(node, name)
                self.assertTrue(any(isinstance(decorator, ast.Name) and decorator.id == "property"
                                    for decorator in method.decorator_list))
        # What the endpoint classes duplicated from the client stays on it.
        for gone in ("read_bdt", "read_fdt", "frames", "i_am_arrivals", "foreign_registration"):
            with self.subTest(gone=gone):
                self.assertFalse(hasattr(BACnetNode, gone))
                self.assertTrue(hasattr(BACnetClient, gone))


if __name__ == "__main__":
    unittest.main()
