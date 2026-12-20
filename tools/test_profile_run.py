"""ROM-free checks of profile capture's input and replay validation."""

from contextlib import redirect_stderr
import io
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import profile_run


ROUTE = dict(suite='ntsc', id='probe', frames=2, content_id='rom', recording_checksum='input')
WORKLOAD = dict(project='retroflux-nes', cases=[ROUTE])
ROW = dict(name='ntsc/probe', first=1, content_id='rom', recording_checksum='input', digest='replay')


class CaptureValidation(unittest.TestCase):
    def assert_rejected(self, responses, message):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / 'capture.json'
            argv = ['profile_run.py', '--trials', '1', '--output', str(path)]
            stderr = io.StringIO()
            with (patch('sys.argv', argv), redirect_stderr(stderr),
                  patch.object(subprocess, 'check_output', side_effect=responses) as output,
                  patch.object(subprocess, 'run') as build, self.assertRaises(SystemExit) as error):
                profile_run.main()
            self.assertEqual(error.exception.code, 1)
            self.assertTrue(stderr.getvalue().endswith(f'profile: {message}\n'))
            self.assertFalse(path.exists())
            for call in output.call_args_list + build.call_args_list:
                self.assertGreater(call.kwargs.get('timeout', 0), 0)

    def test_timeout_is_reported_without_command_details(self):
        self.assert_rejected([subprocess.TimeoutExpired(['lab', 'private'], 1)], 'command timed out')

    def test_rejects_malformed_workload(self):
        for workload in ({}, dict(WORKLOAD, cases=[dict(ROUTE, frames='2')])):
            with self.subTest(workload=workload):
                self.assert_rejected([json.dumps(workload).encode()], 'malformed workload')

    def test_rejects_invalid_replay(self):
        timing = dict(ROW, ns=[1, 1])
        counters = dict(ROW, counters={'work': [0, 1]})
        for timed, counted, message in (
            ({}, counters, 'malformed profile row'),
            (dict(timing, ns='12'), counters, 'malformed timing series'),
            (dict(timing, ns=[1]), counters, 'incomplete timing interval'),
            (timing, dict(counters, counters={'work': [0]}), 'incomplete counter interval'),
            (timing, dict(counters, digest='changed'), 'ntsc/probe: full replay digest changed'),
        ):
            with self.subTest(message=message):
                responses = [json.dumps(WORKLOAD).encode(), 'abc', b'', 'rustc',
                             json.dumps(timed).encode(), json.dumps(counted).encode()]
                self.assert_rejected(responses, message)


if __name__ == '__main__':
    unittest.main()
