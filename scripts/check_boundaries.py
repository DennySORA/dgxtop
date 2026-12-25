#!/usr/bin/env python3
"""Checks what each crate of dgxtop builds on (D-79).

Every crate may use `dgxtop-core`, and beside it only what MAY_USE names.
The crates that compute or decide reach the machine in no other way either:
no file, no process, no socket. `dgxtop` puts the others together and may
use them all. Dependencies of tests alone are free.
"""
import argparse
import json
import re
import sys
from pathlib import Path

# What reaches the kernel, the driver, a database or the terminal.
SYSTEM = {'crossterm', 'libc', 'nix', 'nvml-wrapper', 'ratatui', 'rusqlite', 'rustix', 'signal-hook'}
MAY_USE = {
    'dgxtop-core': set(),
    'dgxtop-compression': set(),
    'dgxtop-collectors': set(),
    'dgxtop-state': {'dgxtop-collectors'},
    'dgxtop-history': {'dgxtop-collectors', 'dgxtop-compression'},
    'dgxtop-manager': {'dgxtop-history', 'dgxtop-state'},
    'dgxtop-ui': {'crossterm', 'ratatui'},
    'dgxtop-adapters': {'libc', 'nix', 'nvml-wrapper', 'rustix'},
    'dgxtop-runtime': {'libc', 'nix', 'signal-hook'},
    'dgxtop-store': {'libc', 'nix', 'rusqlite'},
}
REACH_THE_MACHINE = {'dgxtop-adapters', 'dgxtop-runtime', 'dgxtop-store'}
REACHES = re.compile(r'\bstd::(fs|process|net)\b')


def wrong_dependencies(name, package):
    uses = {used['name'] for used in package['dependencies'] if used.get('kind') != 'dev'}
    checked = {used for used in uses if used in SYSTEM or used.startswith('dgxtop')}
    for used in sorted(checked - MAY_USE[name] - {'dgxtop-core'}):
        yield f'{name} must not use {used}'


def wrong_lines(name, folder):
    for path in sorted(folder.rglob('*.rs')):
        for number, line in enumerate(path.read_text().splitlines(), 1):
            if REACHES.search(line.split('//')[0]):
                yield f'{name} reaches the machine: {path}:{number}: {line.strip()}'


def check(metadata):
    members = set(metadata['workspace_members'])
    packages = {package['name']: package for package in metadata['packages'] if package['id'] in members}
    errors = [f'{name}: a crate with a rule but no code, or the other way round'
              for name in sorted(packages.keys() ^ MAY_USE.keys() ^ {'dgxtop'})]
    for name in sorted(packages.keys() & MAY_USE.keys()):
        errors.extend(wrong_dependencies(name, packages[name]))
        if name not in REACH_THE_MACHINE:
            errors.extend(wrong_lines(name, Path(packages[name]['manifest_path']).parent / 'src'))
    return errors


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument('metadata', type=Path, help='output of cargo metadata --format-version 1 --locked')
    errors = check(json.loads(parser.parse_args().metadata.read_text()))
    print('\n'.join(errors) or 'every crate keeps to its boundaries', file=sys.stderr if errors else sys.stdout)
    return int(bool(errors))


if __name__ == '__main__':
    raise SystemExit(main())
