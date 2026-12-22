"""Checks that Lab Manager works with any VMs. Run: python3 -B -m unittest discover -s apps/LabManager/tests"""
import ast
import ipaddress
from pathlib import Path
import unittest
import xml.etree.ElementTree as ET

SOURCE = Path(__file__).resolve().parents[1] / 'labmanager.py'
TREE = ast.parse(SOURCE.read_text())


def extract(*names, **scope):
    body = [n for n in TREE.body if isinstance(n, ast.FunctionDef) and n.name in names]
    exec(compile(ast.Module(body, []), str(SOURCE), 'exec'), scope)
    return scope


class General(unittest.TestCase):
    def test_networks_are_described_from_their_xml(self):
        facts = extract('network_facts', ET=ET, ipaddress=ipaddress)['network_facts']
        self.assertEqual(facts('<network><forward mode="nat"/><ip address="192.168.122.1" netmask="255.255.255.0"/></network>'),
                         ('NAT', '192.168.122.0/24'))
        self.assertEqual(facts('<network><ip address="10.0.0.1" prefix="24"/></network>'), ('Isolated', '10.0.0.0/24'))
        self.assertEqual(facts('<network><forward mode="bridge"/></network>'), ('Bridged', ''))

    def test_start_order_puts_listed_vms_first_and_keeps_the_rest(self):
        order = extract('start_order', START_ORDER=['db', 'gone'])['start_order']
        self.assertEqual(order({'web', 'db', 'api'}), ['db', 'api', 'web'])

    def test_a_malformed_plan_is_ignored(self):
        scope = extract('load_plan', LAB={'old': 1}, START_ORDER=['old'], WAIT_FOR=['old'],
                        load_settings=lambda: {'plan': {'a': ['server', 'x', 'y'], 'b': 3, 'c': ['boss', '', '']}, 'start_order': 'a', 'wait_for': ['a', 5]})
        scope['load_plan']()
        self.assertEqual((scope['LAB'], scope['START_ORDER']), ({'a': ('server', 'x', 'y')}, []))
        self.assertEqual(scope['WAIT_FOR'], ['a', '5'])
        scope['load_settings'] = lambda: {'plan': [], 'start_order': None}
        scope['load_plan']()
        self.assertEqual((scope['LAB'], scope['START_ORDER']), ({}, []))


if __name__ == '__main__':
    unittest.main()
