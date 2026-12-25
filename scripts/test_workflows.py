"""Rules for the workflows, whose releases run as root on the owner's machines."""
import re
import unittest
from pathlib import Path

WORKFLOWS = sorted((Path(__file__).parent.parent / '.github/workflows').glob('*.yml'))


class WorkflowsTest(unittest.TestCase):
    def test_an_action_is_pinned_to_a_commit(self):
        for path in WORKFLOWS:
            for action in re.findall(r'\buses: (\S+)', path.read_text()):
                # One of this repository comes from the same commit.
                self.assertRegex(action, r'^(\./|\S+@[0-9a-f]{40}$)', path.name)

    def test_what_is_built_comes_from_the_lock_file(self):
        for path in WORKFLOWS:
            for command in re.findall(r'cargo (?:build|test|clippy|check|metadata)\b.*', path.read_text()):
                self.assertIn('--locked', command, path.name)


if __name__ == '__main__':
    unittest.main()
