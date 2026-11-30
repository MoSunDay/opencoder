import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import brain


class BrainRunnerTests(unittest.TestCase):
    def test_failed_native_test_restores_evidence_ownership(self):
        events = []

        def logged(command, _path, env=None, **_kwargs):
            if command[0] == 'cargo':
                return ['/bin/true']
            temp = Path(env['TMPDIR'])
            self.assertEqual(temp.parent, Path('/tmp'))
            (temp / 'failure.txt').write_text('original browser error')
            events.append('test')
            raise subprocess.CalledProcessError(17, command)

        def owner(_temp, identity, recursive=False):
            events.append((identity, recursive))

        with tempfile.TemporaryDirectory() as directory:
            with (patch.object(brain, 'logged', side_effect=logged),
                  patch.object(brain, 'preflight'),
                  patch.object(brain, 'native_temp_owner', side_effect=owner),
                  patch.object(brain.os, 'getuid', return_value=1001),
                  patch.object(brain.os, 'getgid', return_value=1001)):
                with self.assertRaises(subprocess.CalledProcessError):
                    brain.run_suite('browser', Path(directory))
            evidence = list(Path(directory).glob('browser-tmp/*/failure.txt'))
            self.assertEqual(len(evidence), 1)
            self.assertEqual(evidence[0].read_text(), 'original browser error')
        self.assertEqual(events, [('0:0', False), 'test', ('1001:1001', True)])

    def test_browser_process_failure_survives_a_long_rust_backtrace(self):
        fatal = 'pw:browser [pid=21][err] FATAL: renderer launch failed'
        original = 'Brain browser failure: page.goto: Page crashed'
        log = '\n'.join([fatal, original, *[f'frame {i}' for i in range(100)], 'FAILED'])
        excerpt = brain.failure_excerpt(log)
        self.assertTrue(excerpt.startswith(fatal))
        self.assertIn(original, excerpt)
        self.assertTrue(excerpt.endswith('FAILED'))
        self.assertNotIn('frame 0\n', excerpt)

    def test_libtest_panic_block_precedes_the_backtrace_tail(self):
        header = '---- dag_executor_runs_inline_spec_and_writes_artifacts stdout ----'
        log = '\n'.join([
            'running 5 tests', '....', header,
            "thread 'dag_executor_runs_inline_spec_and_writes_artifacts' panicked at "
            'crates/project/tests/executor_team_dag_brain.rs:212:13:',
            'DAG preflight failed: workspace mount is not read-only',
            'stack backtrace:',
            *[f'   {i}: rust_backtrace::capture' for i in range(60)],
            'failures:', '    dag_executor_runs_inline_spec_and_writes_artifacts',
            'test result: FAILED. 4 passed; 1 failed; 0 ignored;'])
        excerpt = brain.failure_excerpt(log)
        priority, tail = excerpt.split('\nLast output:\n')
        self.assertTrue(priority.startswith(header))
        self.assertIn('DAG preflight failed: workspace mount is not read-only', priority)
        self.assertNotIn('rust_backtrace::capture', priority)
        self.assertTrue(tail.endswith('test result: FAILED. 4 passed; 1 failed; 0 ignored;'))

    def test_libtest_stderr_block_is_collected_like_stdout(self):
        header = '---- fixture_test stderr ----'
        log = '\n'.join(['running 1 tests', header,
                         "thread 'fixture_test' panicked at tests/fixture.rs:2:2:",
                         'fixture stderr panic', 'stack backtrace:',
                         *['frame'] * 50, 'FAILED'])
        priority = brain.failure_excerpt(log).split('\nLast output:\n')[0]
        self.assertTrue(priority.startswith(header))
        self.assertIn('fixture stderr panic', priority)
        self.assertNotIn('frame', priority)

    def test_annotation_consumes_carriage_returns_with_splitlines(self):
        # str.splitlines() already ends a line at CR, CRLF and LF: no raw CR ever
        # reaches a line, so no %0D escape is needed (or produced).
        self.assertEqual(brain.annotation('a\r\nb\nc\r\n'), 'a%0Ab%0Ac')
        self.assertNotIn('\r', brain.annotation('a\rb'))

    def test_uncaptured_panic_keeps_its_message_line(self):
        log = '\n'.join(["thread 'brain_browser' panicked at crates/worker/tests/brain_browser.rs:99:5:",
                         'timed out waiting for the canvas', 'ok'])
        excerpt = brain.failure_excerpt(log)
        priority = excerpt.split('\nLast output:\n')[0]
        self.assertTrue(priority.startswith("thread 'brain_browser' panicked at"))
        self.assertIn('timed out waiting for the canvas', priority)

    def test_annotation_keeps_whole_lines_within_the_limit(self):
        text = '\n'.join(f'line {i} 100% failed' for i in range(200))
        message = brain.annotation(text, limit=500)
        self.assertLessEqual(len(message), 500)
        self.assertNotIn('\n', message)
        self.assertIn('100%25 failed', message)
        parts = message.split('%0A')
        self.assertGreater(len(parts), 10)
        self.assertTrue(all(part.startswith('line ') for part in parts), parts[-1])

    def test_failure_report_bounds_the_annotation_and_summarizes_everything(self):
        header = '---- fixture_test stdout ----'
        log = '\n'.join([header, "thread 'fixture_test' panicked at tests/fixture.rs:1:1:",
                         'fixture panic', 'stack backtrace:', *['frame'] * 100, 'FAILED'])
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'project-test-0.log'
            path.write_text(log)
            summary = Path(directory) / 'summary.md'
            output = io.StringIO()
            with (patch.dict(brain.os.environ, {'GITHUB_ACTIONS': 'true',
                                                'GITHUB_STEP_SUMMARY': str(summary)}),
                  patch.object(sys, 'stdout', output)):
                brain.report_failure('project', path, 101)
            command = output.getvalue()
            self.assertIn('::error title=Brain project::', command)
            self.assertLessEqual(len(command.strip()), len('::error title=Brain project::') + 4000)
            self.assertIn('fixture panic', command)
            text = summary.read_text()
            self.assertIn('### Brain project (exit 101)', text)
            self.assertIn('fixture panic', text)
            self.assertTrue(text.rstrip().endswith('FAILED\n```'))

    def test_failed_command_keeps_output_and_exit_status(self):
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / 'failure.log'
            command = [sys.executable, '-c', 'print("fixture failed", flush=True); exit(17)']
            with patch.dict(brain.os.environ, {}, clear=True):
                with self.assertRaises(subprocess.CalledProcessError) as raised:
                    brain.logged(command, log)
            self.assertEqual(raised.exception.returncode, 17)
            self.assertIn('fixture failed', log.read_text())

    def test_native_child_gets_required_paths_without_host_credentials(self):
        env = {'PATH': '/runner/node:/usr/bin', 'DAG_TEST_ROOTFS': '/fixture/rootfs',
               'TMPDIR': '/fixture/tmp', 'CHROME_PATH': '/runner/chromium',
               'GITHUB_TOKEN': 'fixture-secret', 'RUST_BACKTRACE': '1', 'DEBUG': 'pw:browser'}
        with patch.object(brain.os, 'geteuid', return_value=1001):
            command = brain.native_command('/fixture/test', ['--ignored'], env)
        self.assertIn('CHROME_PATH=/runner/chromium', command)
        self.assertIn('TMPDIR=/fixture/tmp', command)
        self.assertNotIn('GITHUB_TOKEN=fixture-secret', command)
        self.assertIn('DEBUG=pw:browser', command)
        self.assertIn('--kill-child', command)
        self.assertIn('private', command)
        self.assertEqual(command[-2:], ['/fixture/test', '--ignored'])

    def test_only_requested_test_artifact_is_selected(self):
        record = {'reason': 'compiler-artifact', 'target': {'name': 'brain_browser'},
                  'profile': {'test': True}, 'executable': '/fixture/brain-test'}
        self.assertEqual(brain.artifact(json.dumps(record), 'brain_browser'), '/fixture/brain-test')
        self.assertIsNone(brain.artifact(json.dumps(record), 'brain_server_restart'))
        record['profile']['test'] = False
        self.assertIsNone(brain.artifact(json.dumps(record), 'brain_browser'))
        self.assertIsNone(brain.artifact('compiler diagnostic', 'brain_browser'))

    def test_missing_image_is_a_failure(self):
        with tempfile.TemporaryDirectory() as directory:
            with patch.object(brain.shutil, 'which', return_value='/usr/bin/tool'):
                with self.assertRaisesRegex(RuntimeError, 'prepare the native test image'):
                    brain.preflight(Path(directory))

    def test_zero_or_ignored_tests_cannot_pass_acceptance(self):
        self.assertEqual(brain.passed_tests('test result: ok. 2 passed; 0 failed; 0 ignored;'), 2)
        for text in ('no tests ran', 'test result: ok. 0 passed; 0 failed; 0 ignored;',
                     'test result: ok. 1 passed; 0 failed; 1 ignored;'):
            with self.assertRaises(RuntimeError):
                brain.passed_tests(text)


if __name__ == '__main__':
    unittest.main()
