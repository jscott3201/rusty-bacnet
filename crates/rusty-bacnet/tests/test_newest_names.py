"""The names later addenda gave older members (#2848).

Each new constant carries the value the old one did, the old constant is
gone (one name per value, no alias), and a property typed by its old
spelling is refused with the new spelling in the error.
"""

from __future__ import annotations

import unittest

from rusty_bacnet import EngineeringUnits, PropertyIdentifier
from test_relinquish import Lab, client

PROPERTIES = (
    ("MAX_MASTER", "MAX_MANAGER", 64),
    ("AUTO_SLAVE_DISCOVERY", "AUTO_SUBORDINATE_DISCOVERY", 169),
    ("MANUAL_SLAVE_ADDRESS_BINDING", "MANUAL_SUBORDINATE_ADDRESS_BINDING", 170),
    ("SLAVE_ADDRESS_BINDING", "SUBORDINATE_ADDRESS_BINDING", 171),
    ("SLAVE_PROXY_ENABLE", "SUBORDINATE_PROXY_ENABLE", 172),
)


class NewestNamesTests(unittest.TestCase):
    def test_the_mstp_properties_take_the_role_terms(self) -> None:
        for old, new, raw in PROPERTIES:
            with self.subTest(property=new):
                value = getattr(PropertyIdentifier, new)
                self.assertEqual(value.to_raw(), raw)
                self.assertEqual(value.name, new)
                self.assertEqual(PropertyIdentifier.from_raw(raw), value)
                self.assertFalse(hasattr(PropertyIdentifier, old))

    def test_the_units_take_addendum_cn_names(self) -> None:
        for old, new, raw in (
            ("DEGREES_KELVIN", "KELVIN", 63),
            ("JOULE_PER_HOURS", "JOULES_PER_HOUR", 247),
            ("WATT_HOURS_REACTIVE", "WATT_REACTIVE_HOURS", 203),
        ):
            with self.subTest(unit=new):
                self.assertEqual(EngineeringUnits[new], raw)
                self.assertEqual(EngineeringUnits(raw).name, new)
                self.assertFalse(hasattr(EngineeringUnits, old))


class TypedPropertyTests(Lab):
    async def test_an_old_spelling_is_refused_with_the_new_one(self) -> None:
        async with client() as c:
            dev = await c.device(self.address)
            for old, new, _ in PROPERTIES:
                typed = old.lower().replace("_", "-")
                wanted = new.lower().replace("_", "-")
                with self.subTest(property=typed), self.assertRaisesRegex(
                    ValueError, f"'{typed}'; it is now '{wanted}'"
                ):
                    dev.read("ao:1", typed)


if __name__ == "__main__":
    unittest.main()
