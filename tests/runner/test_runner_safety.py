"""Regression tests for E2E runner input release and non-destructive artifact handling."""

import importlib.util
import json
from pathlib import Path
import sys
from unittest import mock

import pytest

ROOT = Path(__file__).resolve().parents[2]
SUITE = ROOT / 'tests/e2e'
NATIVE_RUNNER = ROOT / 'bin/files/tests/run.py'

pytest_plugins = ['pytester']


def load_module(name: str, path: Path):
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def make_stub_desktop():
    if str(SUITE) not in sys.path:
        sys.path.insert(0, str(SUITE))
    import driver

    desktop = object.__new__(driver.Desktop)
    desktop.name = 'stub'
    desktop.domain = 'stub-domain'
    desktop.remote = 'atlas@127.0.0.1'
    desktop.base = '/tmp/gds-vm-e2e/test/stub'
    desktop.original_a11y = None
    desktop._inputs_touched = False
    desktop._held_buttons = set()
    desktop._held_keys = set()
    return driver, desktop


def test_native_runner_refuses_existing_artifacts_without_deleting(tmp_path):
    runner = load_module('files_native_runner', NATIVE_RUNNER)
    existing = tmp_path / 'keep-me'
    existing.mkdir()
    sentinel = existing / 'important.txt'
    sentinel.write_text('do not delete', encoding='utf-8')

    with pytest.raises(SystemExit, match='Refusing to overwrite existing --artifacts path'):
        runner.prepare_artifacts_dir(existing, tmp_path)

    assert sentinel.read_text(encoding='utf-8') == 'do not delete'


def test_native_runner_refuses_dangling_symlink_artifacts(tmp_path):
    runner = load_module('files_native_runner', NATIVE_RUNNER)
    dangling = tmp_path / 'dangling-link'
    dangling.symlink_to(tmp_path / 'missing-target')

    with pytest.raises(SystemExit, match='Refusing to overwrite existing --artifacts path'):
        runner.prepare_artifacts_dir(dangling, tmp_path)

    assert dangling.is_symlink()


def test_native_runner_creates_fresh_explicit_and_default_artifact_dirs(tmp_path):
    runner = load_module('files_native_runner', NATIVE_RUNNER)

    explicit = tmp_path / 'nested' / 'fresh-run'
    created = runner.prepare_artifacts_dir(explicit, tmp_path)
    assert created == explicit.resolve()
    assert created.is_dir()

    default_dir = runner.prepare_artifacts_dir(None, tmp_path)
    assert default_dir.parent == tmp_path / 'target/files-e2e'
    assert default_dir.name.startswith('run-')
    assert default_dir.is_dir()


def test_drag_image_releases_pointer_when_focus_expectation_fails(tmp_path):
    driver, desktop = make_stub_desktop()
    sent_events = []

    def fake_qmp(events):
        sent_events.append(events)

    desktop.qmp = fake_qmp
    desktop.call = lambda op, **args: None
    workflow = driver.Workflow(desktop, 'drag-focus-fail', tmp_path)
    workflow.activate = lambda *args, **kwargs: None

    def fail_canvas_focus(name, state, enabled=True):
        if name == 'canvas.png':
            raise AssertionError('canvas did not focus')

    workflow.expect_state = fail_canvas_focus
    target = {'x': 100, 'y': 200, 'screen': (1000, 800), 'name': 'canvas.png'}

    with pytest.raises(AssertionError, match='canvas did not focus'):
        workflow.drag_image(target, (10, 20), (80, 90))

    button_events = [
        event['data']
        for batch in sent_events
        for event in batch
        if event['type'] == 'btn'
    ]
    assert button_events == [
        {'down': True, 'button': 'left'},
        {'down': False, 'button': 'left'},
    ]


def test_drag_image_preserves_primary_error_when_release_also_fails(tmp_path):
    driver, desktop = make_stub_desktop()
    motion_calls = 0

    def flaky_pointer(x, y, screen_size, button=None, *, button_name='left'):
        nonlocal motion_calls
        if button is None:
            motion_calls += 1
            if motion_calls == 3:
                raise RuntimeError('motion QMP transport lost')
        elif button is False:
            raise RuntimeError('release QMP transport lost')

    desktop.pointer = flaky_pointer
    desktop.call = lambda op, **args: None
    workflow = driver.Workflow(desktop, 'drag-release-fail', tmp_path)
    workflow.activate = lambda *args, **kwargs: None
    workflow.expect_state = lambda *args, **kwargs: None
    target = {'x': 50, 'y': 60, 'screen': (1000, 800), 'name': 'canvas.png'}

    with pytest.raises(RuntimeError, match='motion QMP transport lost') as exc_info:
        workflow.drag_image(target, (0, 0), (100, 100))

    notes = getattr(exc_info.value, '__notes__', [])
    assert any('release QMP transport lost' in note for note in notes)
    logged = [json.loads(line) for line in workflow.events.read_text(encoding='utf-8').splitlines()]
    assert any(entry.get('event') == 'cleanup_warning' for entry in logged)


def test_desktop_release_inputs_tracks_and_releases_when_touched():
    driver, desktop = make_stub_desktop()
    sent_payloads = []

    def fake_command(argv, *, input=None, timeout=30):
        sent_payloads.append(json.loads(argv[-1]))
        return '{}'

    with mock.patch.object(driver, 'command', side_effect=fake_command):
        desktop.release_inputs()
        assert sent_payloads == []

        desktop.qmp([{'type': 'btn', 'data': {'down': True, 'button': 'left'}}])
        desktop.qmp([{'type': 'key', 'data': {'down': True, 'key': {'type': 'qcode', 'data': 'super_l'}}}])
        assert desktop._held_buttons == {'left'}
        assert desktop._held_keys == {('qcode', 'super_l')}

        desktop.release_inputs()

    assert desktop._held_buttons == set()
    assert desktop._held_keys == set()
    release_events = sent_payloads[-1]['arguments']['events']
    released_buttons = {e['data']['button'] for e in release_events if e['type'] == 'btn' and not e['data']['down']}
    released_keys = {e['data']['key']['data'] for e in release_events if e['type'] == 'key' and not e['data']['down']}
    assert {'left', 'middle', 'right'}.issubset(released_buttons)
    assert {'ctrl', 'shift', 'alt', 'super_l'}.issubset(released_keys)


def test_case_teardown_releases_inputs_on_failure(pytester):
    trace_file = pytester.path / 'teardown-trace.json'
    pytester.makeconftest(f'''
import importlib.util
import json
from pathlib import Path
import sys

sys.path.insert(0, {str(SUITE)!r})
spec = importlib.util.spec_from_file_location('gds_vm_plugin', {str(SUITE / 'conftest.py')!r})
plugin = importlib.util.module_from_spec(spec)
sys.modules[spec.name] = plugin
spec.loader.exec_module(plugin)
pytest_plugins = ['gds_vm_plugin']

TRACE = Path({str(trace_file)!r})
EVENTS = []

class FakeDesktop:
    def __init__(self, name, artifacts, bundle, guest_bin_dir=None):
        self.name = name
        self.artifacts = artifacts
        self.base = '/tmp/fake'
        self.remote = 'atlas@127.0.0.1'

    def call(self, op, **args):
        EVENTS.append(f'call:{{op}}')
        return None

    def release_inputs(self):
        EVENTS.append('release_inputs')

    def close(self):
        EVENTS.append('desktop_close')
        TRACE.write_text(json.dumps(EVENTS))

class FakeWorkflow:
    def __init__(self, desktop, case_id, artifacts):
        self.desktop = desktop
        self.artifacts = artifacts
        self.last_step = 'fake-step'

    def checkpoint(self, name):
        EVENTS.append(f'checkpoint:{{name}}')

    def close(self):
        EVENTS.append('workflow_close')

    def collect(self):
        EVENTS.append('workflow_collect')

plugin.Desktop = FakeDesktop
plugin.Workflow = FakeWorkflow
''')
    pytester.makepyfile('''
def test_failing_drag(case):
    assert False, 'primary drag failure'
''')
    result = pytester.runpytest_subprocess('--vm', 'ubuntu', '--artifacts', str(pytester.path / 'evidence'))
    result.assert_outcomes(failed=1)
    events = json.loads(trace_file.read_text(encoding='utf-8'))
    assert events == [
        'checkpoint:final',
        'release_inputs',
        'workflow_close',
        'workflow_collect',
        'desktop_close',
    ]
