"""Tests of scripts/check_boundaries.py."""
import tempfile
import unittest
from pathlib import Path

import check_boundaries

CRATES = {'dgxtop', *check_boundaries.MAY_USE}


class CheckBoundariesTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)

    def check(self, *edges, crates=CRATES):
        """The errors of a workspace in which `edges` are (crate, uses, kind)."""
        return check_boundaries.check({
            'workspace_members': sorted(crates),
            'packages': [{
                'id': name,
                'name': name,
                'manifest_path': str(self.root / name / 'Cargo.toml'),
                'dependencies': [{'name': used, 'kind': kind} for user, used, kind in edges if user == name],
            } for name in sorted(crates)],
        })

    def write(self, path, text):
        (self.root / path).parent.mkdir(parents=True)
        (self.root / path).write_text(text)

    def test_what_a_crate_builds_on_is_allowed(self):
        edges = [(name, used, None) for name, uses in check_boundaries.MAY_USE.items()
                 for used in uses | {'dgxtop-core', 'serde'}]
        everything = [('dgxtop', name, None) for name in CRATES - {'dgxtop'}]
        self.assertEqual(self.check(*edges, *everything), [])
        self.assertEqual(self.check(('dgxtop-ui', 'dgxtop-store', 'dev')), [], 'a test may')

    def test_everything_else_is_an_error(self):
        for name, used in [
            ('dgxtop-ui', 'dgxtop-state'),
            ('dgxtop-manager', 'dgxtop-store'),
            ('dgxtop-store', 'dgxtop-history'),
            ('dgxtop-core', 'dgxtop'),
            ('dgxtop-history', 'rusqlite'),
            ('dgxtop-ui', 'libc'),
        ]:
            for kind in (None, 'build'):
                self.assertEqual(self.check((name, used, kind)), [f'{name} must not use {used}'])

    def test_who_only_computes_reads_no_file(self):
        self.write('dgxtop-state/src/live/mod.rs', '// std::fs is told of here\nuse std::fs::read;\n')
        self.write('dgxtop-store/src/lib.rs', 'use std::fs::read;\n')
        [error] = self.check()
        self.assertTrue(error.startswith('dgxtop-state reaches the machine: '), error)
        self.assertTrue(error.endswith('mod.rs:2: use std::fs::read;'), error)

    def test_every_crate_has_a_rule(self):
        for crates in (CRATES - {'dgxtop-state'}, CRATES | {'dgxtop-new'}):
            self.assertEqual(len(self.check(crates=crates)), 1)


if __name__ == '__main__':
    unittest.main()
