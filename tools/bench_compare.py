"""Compare synthetic SDK frames against a trusted Git commit, alternating AB/BA."""

import argparse
from pathlib import Path
import re
from statistics import median
import subprocess
import sys
import tempfile


def build(root, target):
    subprocess.run(['cargo', 'build', '--release', '--locked', '--example', 'bench',
                    '--target-dir', target, '--quiet'], cwd=root, check=True)
    return target / 'release/examples/bench'


def trial(binary):
    # A CPU regression can stop the guest from ever reaching VBlank.
    output = subprocess.check_output([binary], text=True, timeout=120).strip()
    match = re.fullmatch(r'([1-9][0-9]*) ([1-9][0-9]*) ([a-f0-9]{16})', output)
    if not match:
        raise ValueError(f'Invalid benchmark result: {output!r}')
    frames, ns, checksum = match.groups()
    return (int(frames), checksum), int(ns) / int(frames) / 1000


def compare(args, tmp):
    commit = subprocess.check_output(['git', 'rev-parse', '--verify', '--end-of-options',
                                      args.ref + '^{commit}'], text=True).strip()
    print(f'{commit} vs worktree | release | {subprocess.check_output(["rustc", "-V"], text=True).strip()}', flush=True)
    base = tmp / 'base'
    base.mkdir()
    archive = subprocess.check_output(['git', 'archive', '--format=tar', commit])
    subprocess.run(['tar', '-xf', '-', '-C', base], input=archive, check=True)
    harness = Path('examples/bench.rs')
    (base / harness).parent.mkdir(exist_ok=True)
    (base / harness).write_bytes(harness.read_bytes())
    binaries = [build(base, tmp / 'a'), build('.', tmp / 'b')]
    times = [[], []]
    expected = None
    for pair in range(args.pairs):
        for side in (0, 1) if pair % 2 == 0 else (1, 0):
            result, elapsed = trial(binaries[side])
            if expected is None:
                expected = result
            elif expected != result:
                raise ValueError(f'Frame count or A/V checksum changed: {expected} vs {result}')
            times[side].append(elapsed)
    before, after = times
    delta = median(b / a - 1 for a, b in zip(before, after))
    print(f'{args.pairs} pairs, {expected[0]} measured frames, matching A/V checksum {expected[1]}')
    print(f'Median us/frame {median(before):.2f} -> {median(after):.2f}; paired change {delta:+.2%}')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('ref', help='trusted local Git revision (executes native code)')
    parser.add_argument('--pairs', type=int, default=4)
    args = parser.parse_args()
    if args.pairs < 1:
        parser.error('--pairs must be positive')
    try:
        with tempfile.TemporaryDirectory() as directory:
            compare(args, Path(directory))
    except (ValueError, OSError, subprocess.SubprocessError) as error:
        sys.exit(str(error))
