"""Exercise the host export with an original test cartridge, never private input."""

import argparse
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--core', type=Path, help='trusted host-native export instead of a fresh build')
    args = parser.parse_args()
    override = os.environ.get('RETROFLUX_LAB')
    if override:
        if not Path(override).is_absolute() or not Path(override).is_file():
            parser.error('RETROFLUX_LAB must be an absolute path to a trusted Lab')
        lab = [override]
    elif sys.platform == 'win32':
        parser.error('set RETROFLUX_LAB to the trusted Lab executable on Windows')
    else:
        lab = ['sh', 'tools/lab.sh']
        # Provision the pinned tool outside the timeout for native execution.
        subprocess.run([*lab, '--version'], stdout=sys.stderr, check=True)
    core = args.core
    if core is None:
        subprocess.run(['cargo', 'build', '--locked', '--release', '--target-dir', 'target',
                        '-p', 'retroflux-nes-libretro'], check=True)
        if sys.platform == 'win32':
            filename = 'retroflux_nes_libretro.dll'
        elif sys.platform == 'darwin':
            filename = 'libretroflux_nes_libretro.dylib'
        else:
            filename = 'libretroflux_nes_libretro.so'
        core = Path('target/release') / filename
    core = core.resolve(strict=True)
    with tempfile.TemporaryDirectory() as scratch:
        rom = Path(scratch) / 'conformance.nes'
        subprocess.run(['cargo', 'run', '--locked', '--release', '--example', 'conformance',
                        '--', rom], check=True)
        subprocess.run([*lab, 'conformance', '--core', core, '--content', rom,
                        '--require-state', '--require-save'], check=True, timeout=120)
    out = Path('target/info')
    out.mkdir(parents=True, exist_ok=True)
    subprocess.run([*lab, 'core-info', '--core', core, '--metadata', 'libretro/core-info.toml',
                    '--output-dir', out], stdout=sys.stderr, check=True, timeout=30)


if __name__ == '__main__':
    try:
        main()
    except subprocess.TimeoutExpired as error:
        sys.exit(f'Lab timed out after {error.timeout} seconds')
