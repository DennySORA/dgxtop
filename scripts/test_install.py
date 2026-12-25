"""Tests of install.sh on a release in a folder of this host.

A small script stands for dgxtop, and `uname` and `ldd` pretend to be on
another host. Nothing comes from the network, nothing goes outside the
folder of the test.
"""
import hashlib
import os
import platform
import shutil
import subprocess
import tarfile
import tempfile
import unittest
from pathlib import Path

INSTALLER = Path(__file__).parent.parent / 'install.sh'
TARGET = f'{platform.machine()}-unknown-linux-gnu'
TAG = 'v9.8.7'


def script(*lines):
    return '\n'.join(['#!/bin/sh', *lines, ''])


def program(version='9.8.7', target=TARGET, more=''):
    return script(f"echo 'dgxtop {version}'", f"echo 'target: {target}'", more)


INSTALLED = program('2.0.0')


class InstallTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.home = Path(folder.name)
        self.release, self.bin, self.tools = (self.home / name for name in ('release', 'bin', 'tools'))
        for folder in (self.release, self.bin, self.tools):
            folder.mkdir()
        self.write(self.bin / 'dgxtop', INSTALLED)

    def write(self, path, text):
        path.write_text(text)
        path.chmod(0o755)

    def publish(self, tag=TAG, text=program(), beside=()):
        """Puts `text` into the archive of `tag`, with its checksum."""
        archive = self.release / f'dgxtop-{tag}-{TARGET}.tar.gz'
        with tempfile.TemporaryDirectory(dir=self.home) as staging, tarfile.open(archive, 'w:gz') as packed:
            for name in ('dgxtop', *beside):
                self.write(Path(staging) / name, text)
                packed.add(Path(staging) / name, arcname=name)
        self.sum = hashlib.sha256(archive.read_bytes()).hexdigest()
        (self.release / 'SHA256SUMS').write_text(f'{self.sum}  {archive.name}\n')

    def run_installer(self, *arguments):
        environment = {'HOME': str(self.home), 'PATH': f'{self.tools}:{os.environ["PATH"]}'}
        command = ['bash', INSTALLER, '--install-dir', self.bin, *arguments]
        return subprocess.run(command, env=environment, capture_output=True, text=True, check=False)

    def install(self, tag=TAG):
        return self.run_installer('--version', tag, '--base-url', f'file://{self.release}')

    def files(self):
        return {path.name: path.read_text() for path in self.bin.iterdir()}

    def assert_installed(self, answer):
        self.assertEqual(answer.returncode, 0, answer.stderr)
        self.assertEqual(self.files(), {'dgxtop': program(), 'dgxtop.previous': INSTALLED})

    def assert_refused(self, answer, why):
        self.assertNotEqual(answer.returncode, 0)
        self.assertIn(why, answer.stderr)
        self.assertEqual(self.files(), {'dgxtop': INSTALLED})

    def pretend(self, flag, answer):
        """`uname` answers `flag` like another host."""
        self.write(self.tools / 'uname', script(
            f'[ "$1" = "{flag}" ] && echo "{answer}" && exit', f'exec {shutil.which("uname")} "$@"'))

    def test_the_previous_program_stays_for_the_way_back(self):
        self.publish()
        self.assert_installed(self.install())
        back = self.run_installer('--rollback')
        self.assertEqual(back.returncode, 0, back.stderr)
        self.assertEqual(self.files(), {'dgxtop': INSTALLED, 'dgxtop.previous': program()})
        (self.bin / 'dgxtop.previous').unlink()
        self.assert_refused(self.run_installer('--rollback'), 'no previous binary')

    def test_a_tag_needs_no_v(self):
        self.publish()
        self.assert_installed(self.install(TAG.removeprefix('v')))

    def test_a_long_report_breaks_no_pipe(self):
        text = program(more='i=0; while [ $i -lt 5000 ]; do echo "line $i of a long report"; i=$((i+1)); done')
        self.publish(text=text)
        answer = self.install()
        self.assertEqual(answer.returncode, 0, answer.stderr)

    def test_a_program_that_is_not_the_one_asked_for_is_refused(self):
        needs_more = script('echo "dgxtop: libc.so.6: version GLIBC_2.99 not found" >&2', 'exit 1')
        for tag, text, why in [
            ('v9.9.9', program(), 'binary version does not match'),
            ('v9.8', program(), 'binary version does not match'),
            (TAG, program(target='sparc-unknown-linux-gnu'), 'binary target does not match'),
            (TAG, needs_more, 'needs a newer glibc'),
            (TAG, script('exit 1'), 'does not run on this host'),
        ]:
            with self.subTest(tag=tag, text=text):
                self.publish(tag, text)
                self.assert_refused(self.install(tag), why)

    def test_an_archive_that_is_not_the_published_one_is_refused(self):
        self.publish(beside=['README'])
        self.assert_refused(self.install(), 'exactly one entry')
        sums = self.release / 'SHA256SUMS'
        for text, why in [
            (f'{"0" * 64}  dgxtop-{TAG}-{TARGET}.tar.gz\n', 'checksum mismatch'),
            (f'{self.sum}  dgxtop-{TAG}-{TARGET}.tar.gz.old\n', 'SHA256SUMS has no entry'),
        ]:
            sums.write_text(text)
            self.assert_refused(self.install(), why)

    def test_a_release_that_is_not_there_is_refused(self):
        self.assert_refused(self.install(), f'could not download dgxtop-{TAG}-{TARGET}.tar.gz')
        plain = self.run_installer('--version', TAG, '--base-url', 'http://example.invalid/release')
        self.assert_refused(plain, 'refusing non-https URL')
        for earlier in ('v0.2.5', '0.1.0', 'v1.0.0'):
            self.assert_refused(self.install(earlier), 'a release of the earlier dgxtop')

    def test_a_host_without_a_build_is_refused(self):
        self.publish()
        self.pretend('-s', 'Darwin')
        self.assert_refused(self.install(), 'dgxtop supports Linux only (found Darwin)')
        self.pretend('-r', '4.4.0-19041-Microsoft')
        self.assert_refused(self.install(), 'WSL 1 is not supported')
        self.pretend('-m', 'riscv64')
        self.assert_refused(self.install(), 'unsupported architecture: riscv64')
        # musl tells its name on the error output and exits with 1.
        self.write(self.tools / 'ldd', script("echo 'musl libc (x86_64)' >&2", 'exit 1'))
        self.pretend('-m', platform.machine())
        self.assert_refused(self.install(), 'no musl fallback')

    def test_wsl_2_is_told_about_its_driver(self):
        self.publish()
        self.pretend('-r', '5.15.153.1-microsoft-standard-WSL2')
        answer = self.install()
        self.assert_installed(answer)
        self.assertIn('WSL 2 detected', answer.stdout)


if __name__ == '__main__':
    unittest.main()
