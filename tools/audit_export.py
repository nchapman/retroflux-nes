"""Require a reviewed license expression for every export dependency."""

import subprocess
import sys


# Exact expressions, not an SPDX parser. Select MIT where offered, plus
# Unicode-3.0 where required; select CC0 for the other alternatives.
REVIEWED = {
    'MIT',
    'MIT OR Apache-2.0',
    'Apache-2.0 OR MIT',
    'Zlib OR Apache-2.0 OR MIT',
    '(MIT OR Apache-2.0) AND Unicode-3.0',
    'CC0-1.0 OR Apache-2.0 OR Apache-2.0 WITH LLVM-exception',
    'CC0-1.0 OR MIT-0 OR Apache-2.0',
}


def main():
    # Inspect the shipped library, not dev dependencies or test-only tools.
    # cargo-deny's private-package exclusion also skips the pinned SDK.
    core = 'retroflux-nes'
    export = core + '-libretro'
    tree = subprocess.check_output([
        'cargo', 'tree', '--locked', '-p', export, '--all-features', '--target', 'all',
        '--edges', 'normal,build', '--prefix', 'none', '--format', '{p}|{l}',
    ], text=True)
    packages = set()
    unknown = set()
    for row in tree.splitlines():
        package, separator, expression = row.removesuffix(' (*)').rpartition('|')
        if not separator or not package.strip():
            sys.exit('Malformed cargo tree output; cannot review export dependencies')
        name = package.split()[0]
        packages.add(name)
        allowed = {'GPL-2.0-only'} if name in {core, export} else REVIEWED
        if expression not in allowed:
            unknown.add(f'{name}: {expression or "no license declared"}')
    if not {core, export, 'retroflux-libretro-export'} <= packages:
        sys.exit('Incomplete export graph')
    if unknown:
        sys.exit('Review export dependency licenses: ' + ', '.join(sorted(unknown)))
    print('Export license expressions match policy; review native dependencies and notices separately.')


if __name__ == '__main__':
    main()
