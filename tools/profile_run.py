"""Capture separate trusted NES release passes; analyze the result offline with Lab."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import sys


BUILD_TIMEOUT = 1800  # Lab may also need to build the pinned executable.
METADATA_TIMEOUT = 30
REPLAY_TIMEOUT = 600


def output(cmd, *, timeout, **kwargs):
    return subprocess.check_output(cmd, timeout=timeout, **kwargs)


def decode(data, kind):
    try:
        return json.loads(data)
    except ValueError:
        raise ValueError(f'malformed {kind}') from None


def integer_series(series, minimum):
    return isinstance(series, list) and all(type(n) is int and n >= minimum for n in series)


def build(kind, features):
    target = Path('target/profile-build') / kind
    subprocess.run(['cargo', 'build', '--quiet', '--locked', '--release', '--example',
                    'profile', '--target-dir', target, *features], check=True, timeout=BUILD_TIMEOUT)
    return target / 'release/examples' / ('profile.exe' if os.name == 'nt' else 'profile')


def pass_rows(binary, workload, args):
    cmd = [binary, str(args.first)]
    if args.frames is not None:
        cmd.append(str(args.frames))
    return [decode(line, 'profile row')
            for line in output(cmd, input=workload, timeout=REPLAY_TIMEOUT).splitlines()]


def capture(args):
    cmd = ['sh', 'tools/lab.sh', '--local', 'retroflux.local.toml', 'suite', 'workload',
           '--suite', args.suite, '--json']
    if args.case:
        cmd += ['--case', args.case]
    workload = output(cmd, timeout=BUILD_TIMEOUT)
    data = decode(workload, 'workload')
    if (not isinstance(data, dict) or not isinstance(data.get('project'), str)
            or not isinstance(data.get('cases'), list)):
        raise ValueError('malformed workload')
    cases = []
    route_keys = ('suite', 'id', 'content_id', 'recording_checksum')
    for route in data['cases']:
        if (not isinstance(route, dict) or type(route.get('frames')) is not int
                or route['frames'] < 1
                or any(not isinstance(route.get(key), str) for key in route_keys)):
            raise ValueError('malformed workload')
        name = f"{route['suite']}/{route['id']}"
        count = args.frames if args.frames is not None else route['frames'] - args.first + 1
        if count <= 0 or args.first + count - 1 > route['frames']:
            raise ValueError(f'{name}: window outside recording')
        cases.append(dict(name=name, first=args.first, content_id=route['content_id'],
                          recording_checksum=route['recording_checksum']))
    if not cases or (args.case and len(cases) != 1):
        raise ValueError('unexpected workload selection')

    revision = output(['git', 'rev-parse', 'HEAD'], text=True, timeout=METADATA_TIMEOUT).strip()
    if output(['git', 'status', '--porcelain'], timeout=METADATA_TIMEOUT):
        revision += '-dirty'
    toolchain = output(['rustc', '-V'], text=True, timeout=METADATA_TIMEOUT).strip()
    result = dict(schema='retroflux.profile.v1', project=data['project'], revision=revision,
                  toolchain=toolchain, cases=cases)
    time = build('time', [])
    instrument = build('counters', ['--features', 'profile'])
    for i, binary in enumerate([time] * args.trials + [instrument]):
        timing = i < args.trials
        print(f'Timing {i + 1}/{args.trials}' if timing else 'Counting work', file=sys.stderr)
        rows = pass_rows(binary, workload, args)
        if len(rows) != len(cases):
            raise ValueError('missing or extra profile cases')
        for row, case, route in zip(rows, cases, data['cases'], strict=True):
            expected = {key: case[key] for key in ('name', 'first', 'content_id', 'recording_checksum')}
            if (not isinstance(row, dict) or not isinstance(row.get('digest'), str)
                    or any(type(row.get(key)) is not type(value) for key, value in expected.items())):
                raise ValueError('malformed profile row')
            if any(row[key] != value for key, value in expected.items()):
                raise ValueError(f"{case['name']}: route identity or window changed")
            if row['digest'] != case.setdefault('digest', row['digest']):
                raise ValueError(f"{case['name']}: full replay digest changed")
            count = args.frames if args.frames is not None else route['frames'] - args.first + 1
            if timing:
                ns = row.get('ns')
                if not integer_series(ns, 1):
                    raise ValueError('malformed timing series')
                if len(ns) != count:
                    raise ValueError('incomplete timing interval')
                case.setdefault('trials', []).append(ns)
            else:
                counters = row.get('counters')
                if (not isinstance(counters, dict)
                        or any(not integer_series(series, 0) for series in counters.values())):
                    raise ValueError('malformed counter series')
                if not counters or any(len(series) != count for series in counters.values()):
                    raise ValueError('incomplete counter interval')
                case['counters'] = counters
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--suite', choices=('ntsc', 'tas'), default='ntsc')
    parser.add_argument('--case', help='one frozen case ID (default: entire suite)')
    parser.add_argument('--first', type=int, default=1, help='one-based first measured frame')
    parser.add_argument('--frames', type=int, help='window length (default: through final frame)')
    parser.add_argument('--trials', type=int, default=3, help='independent release timing passes (1–10)')
    parser.add_argument('--output', type=Path, required=True, help='new capture JSON file')
    args = parser.parse_args()
    if args.first < 1 or (args.frames is not None and args.frames < 1) or not 1 <= args.trials <= 10:
        parser.error('expected positive frame counts and 1–10 trials')
    if os.path.lexists(args.output):
        parser.error('output already exists')
    try:
        data = json.dumps(capture(args), separators=(',', ':'), allow_nan=False).encode()
        if len(data) > 32 << 20:
            raise ValueError('capture exceeds Lab’s 32 MiB limit; select a shorter window or fewer cases')
        args.output.parent.mkdir(parents=True, exist_ok=True)
        with os.fdopen(os.open(args.output, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), 'wb') as out:
            out.write(data)
    except subprocess.CalledProcessError as error:
        # Do not include the workload's private data in diagnostics.
        parser.exit(1, f'profile: command failed (exit {error.returncode})\n')
    except subprocess.TimeoutExpired:
        parser.exit(1, 'profile: command timed out\n')
    except (ValueError, OSError) as error:
        parser.exit(1, f'profile: {error}\n')


if __name__ == '__main__':
    main()
