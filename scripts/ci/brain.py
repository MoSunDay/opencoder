#!/usr/bin/env python3
"""Build as the invoking user; isolate privileged native test processes."""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

REPO = Path(__file__).resolve().parents[2]
ANNOTATION_LIMIT = 4000
PRIORITY_LIMIT = 12000
TAIL_LINES = 40
LIBTEST_FAILURE = re.compile(r'^---- (\S+) (?:stdout|stderr) ----$')
LIBTEST_BLOCK_END = ('stack backtrace:', 'note: run with', 'failures:')
SUITES = {
    'project': ('opencoder-project', None, []),
    'milestone': ('opencoder-brain', 'milestone', []),
    'scheduler': ('opencoder-worker', 'brain_scheduler_v4', []),
    'restart': ('opencoder-worker', 'brain_server_restart', []),
    'browser': ('opencoder-worker', 'brain_browser', [
        '--exact', 'schema_seven_canvas_parallel_return_and_execution_detail',
        '--ignored', '--nocapture']),
}
NATIVE = {'project', 'restart', 'browser'}


def artifact(line, target):
    try:
        record = json.loads(line)
    except ValueError:
        return None
    if (record.get('reason') == 'compiler-artifact'
            and (target is None or record.get('target', {}).get('name') == target)
            and record.get('profile', {}).get('test')):
        return record.get('executable')
    return None


def libtest_failures(lines):
    """Panic messages of failed libtest tests, without the backtrace frames.

    libtest prints each failure as a ``---- <name> stdout ----`` or
    ``---- <name> stderr ----`` block ending at ``stack backtrace:``; a panic
    raised outside capture keeps its message on the following line.
    """
    blocks, index = [], 0
    while index < len(lines):
        line = lines[index]
        if LIBTEST_FAILURE.match(line):
            block = [line]
            index += 1
            while (index < len(lines) and len(block) <= 80
                   and not lines[index].startswith(LIBTEST_BLOCK_END)):
                block.append(lines[index])
                index += 1
            blocks.append('\n'.join(block))
        elif 'panicked at' in line:
            blocks.append('\n'.join(lines[index:index + 2]))
            index += 2
        else:
            index += 1
    return blocks


def failure_excerpt(log):
    lines = log.splitlines()
    fatal = [line for line in lines if 'FATAL:' in line or 'Received signal' in line]
    original = [line for line in lines if 'Brain browser failure:' in line
                or 'Browser host resources:' in line]
    errors = [line for line in lines if '[err]' in line and ':ERROR:' in line
              and 'dbus/' not in line]
    priority = '\n'.join(dict.fromkeys(
        fatal + original + libtest_failures(lines) + errors[-8:]))[:PRIORITY_LIMIT]
    return priority + '\nLast output:\n' + '\n'.join(lines[-TAIL_LINES:])


def annotation(text, limit=ANNOTATION_LIMIT):
    """Escape an excerpt for a workflow command, keeping whole lines."""
    kept, size = [], 0
    for line in text.splitlines():
        escaped = line.replace('%', '%25')
        if size + len(escaped) + len('%0A') > limit:
            break
        kept.append(escaped)
        size += len(escaped) + len('%0A')
    return '%0A'.join(kept)


def report_failure(label, path, code):
    tail = failure_excerpt(path.read_text(errors='replace'))
    print(f'{label} failed with exit code {code}; log: {path}', file=sys.stderr)
    if os.environ.get('GITHUB_ACTIONS') == 'true':
        print(f'::error title=Brain {label}::{annotation(tail)}')
    summary = os.environ.get('GITHUB_STEP_SUMMARY')
    if summary:
        with open(summary, 'a') as stream:
            stream.write(f'### Brain {label} (exit {code})\n\n```text\n{tail}\n```\n')


def logged(command, path, env=None, target=None):
    executables = []
    print('Running:', ' '.join(map(str, command)), flush=True)
    with path.open('w') as stream:
        process = subprocess.Popen(command, cwd=REPO, env=env, text=True,
                                   stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        with process.stdout:
            for line in process.stdout:
                stream.write(line)
                stream.flush()
                executable = artifact(line, target)
                if executable and executable not in executables:
                    executables.append(executable)
                if not line.startswith('{'):
                    print(line, end='', flush=True)
                else:
                    try:
                        rendered = json.loads(line).get('message', {}).get('rendered')
                        if rendered:
                            print(rendered, end='', flush=True)
                    except (ValueError, AttributeError):
                        print(line, end='', flush=True)
        code = process.wait()
    if code:
        report_failure(path.stem, path, code)
        raise subprocess.CalledProcessError(code, command)
    return executables


def native_command(executable, arguments, env):
    # A private PID namespace also kills leftover fixture children on exit.
    command = ['unshare', '--mount', '--pid', '--fork', '--kill-child',
               '--mount-proc', '--propagation', 'private', '--',
               str(executable), *arguments]
    if os.geteuid() != 0:
        keys = ('PATH', 'DAG_TEST_ROOTFS', 'TMPDIR', 'CHROME_PATH',
                'RUST_BACKTRACE', 'RUST_TEST_THREADS', 'DEBUG')
        command = ['sudo', '-n', '--', 'env',
                   *(f'{key}={env[key]}' for key in keys if key in env), *command]
    return command


def native_temp_owner(temp, owner, recursive=False):
    prefix = ['sudo', '-n', '--'] if os.geteuid() != 0 else []
    subprocess.run([*prefix, 'chown', *(['-R'] if recursive else []),
                    owner, str(temp)], check=True)


def preflight(image):
    # The image directory only holds the runners under usr/bin; the historical
    # DAG_TEST_ROOTFS name is kept because the e2e harnesses still read it.
    for name in ('runc', 'mount.nfs', 'unshare', 'cc', 'node'):
        if shutil.which(name) is None:
            raise RuntimeError(f'required native test dependency missing: {name}')
    infos = []
    for name in ('dag-runner', 'agent-step-runner', 'agent-session-runner'):
        path = image / 'usr/bin' / name
        if not path.is_file() or path.is_symlink():
            raise RuntimeError(f'prepare the native test image first: missing {path}')
        # The session runner only accepts its execution environment, not CLI flags.
        if name != 'agent-session-runner':
            infos.append(json.loads(subprocess.check_output([path, '--build-info'], text=True)))
    if any(info != infos[0] for info in infos[1:]):
        raise RuntimeError('native test runner build metadata differs')
    # ContainerFixture additionally compares the image with the test executable.


def passed_tests(log):
    result = re.search(r'test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored;', log)
    if not result or int(result[1]) == 0 or int(result[2]) != 0 or int(result[3]) != 0:
        raise RuntimeError('test run must pass at least one test without failures or ignored tests')
    return int(result[1])


def run_suite(suite, output):
    package, target, arguments = SUITES[suite]
    selection = ['--test', target] if target else []
    executables = logged(['cargo', 'test', '--locked', '-p', package, *selection,
                          '--no-run', '--message-format=json'],
                         output / f'{suite}-build.log', target=target)
    if not executables or any(not Path(path).is_file() for path in executables):
        raise RuntimeError(f'cargo did not produce the {suite} test executables')
    archive = output / f'{suite}-tmp'
    archive.mkdir(exist_ok=True)
    if suite in NATIVE:
        preflight(output / 'rootfs')
    # Capability-free Chromium children cannot traverse runner-private parents,
    # even when their immediate temporary directory belongs to root.
    temp = (Path(tempfile.mkdtemp(prefix=f'oc-brain-{suite}-', dir='/tmp'))
            if suite in NATIVE else archive)
    env = {**os.environ, 'TMPDIR': str(temp), 'RUST_BACKTRACE': '1',
           'DAG_TEST_ROOTFS': str(output / 'rootfs')}
    if suite == 'browser':
        env['DEBUG'] = 'pw:browser'
    try:
        if suite in NATIVE:
            # Chromium drops capabilities: root still needs to own TMPDIR to
            # create shared memory in a directory originally made by the runner.
            native_temp_owner(temp, '0:0')
        count = 0
        for index, executable in enumerate(executables):
            command = [executable, *arguments]
            if suite in NATIVE:
                command = native_command(executable, arguments, env)
            log = output / f'{suite}-test-{index}.log'
            logged(command, log, env)
            count += passed_tests(log.read_text())
        (output / f'{suite}-result.json').write_text(json.dumps({
            'suite': suite, 'executables': executables, 'passed': count, 'exit_code': 0,
        }, indent=2) + '\n')
    finally:
        if suite in NATIVE:
            # Only this suite's temporary evidence can be owned by root.
            native_temp_owner(temp, f'{os.getuid()}:{os.getgid()}', recursive=True)
            shutil.move(str(temp), archive / temp.name)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', required=True, type=Path)
    parser.add_argument('stage', choices=['prepare', *SUITES])
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    try:
        if args.stage == 'prepare':
            # The directory keeps the historical DAG_TEST_ROOTFS name; it holds
            # only the usr/bin runners of the image.
            logged(['bash', str(REPO / 'scripts/prepare-dag-rootfs.sh'),
                    str(output / 'rootfs')], output / 'prepare.log')
            preflight(output / 'rootfs')
        else:
            run_suite(args.stage, output)
    except (OSError, RuntimeError, ValueError) as error:
        path = output / f'{args.stage}-error.log'
        path.write_text(str(error) + '\n')
        report_failure(args.stage, path, 1)
        raise


if __name__ == '__main__':
    try:
        main()
    except subprocess.CalledProcessError as error:
        sys.exit(error.returncode if error.returncode > 0 else 1)
    except (OSError, RuntimeError, ValueError) as error:
        print(f'Brain acceptance: {error}', file=sys.stderr)
        sys.exit(1)
