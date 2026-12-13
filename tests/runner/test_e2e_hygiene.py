"""AST hygiene checks enforcing straight-line, deterministic VM E2E test suites."""

import ast
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
E2E_DIR = ROOT / 'tests/e2e'

# Exact shrinking allowlist for pre-existing benign control flow in top-level test bodies.
# Adding any new branch/loop to a test body fails immediately; refactoring either entry below
# into a driver/helper also reminds the author to remove it here.
EXISTING_TOP_LEVEL_CONTROL_FLOW = {
    (
        'test_images.py',
        'test_I20_blur_previews_before_release_and_preserves_surrounding_pixels',
        'If',
    ),
    (
        'test_images.py',
        'test_I28_brush_freehand_stroke_and_style',
        'For',
    ),
}

FORBIDDEN_SLEEP_CALLS = {'sleep', 'time.sleep', 'asyncio.sleep'}
FORBIDDEN_SKIP_ATTRS = {'skip', 'skipif', 'xfail'}


def _dotted_name(node: ast.AST) -> str:
    if isinstance(node, ast.Name):
        return node.id
    if isinstance(node, ast.Attribute):
        prefix = _dotted_name(node.value)
        return f'{prefix}.{node.attr}' if prefix else node.attr
    return ''


def _collect_body_control_flow(
    stmts: list[ast.stmt],
    filename: str,
    test_name: str,
    out: list[tuple[str, str, str, int]],
) -> None:
    for stmt in stmts:
        if isinstance(stmt, (ast.If, ast.For, ast.AsyncFor, ast.While, ast.Match)):
            out.append((filename, test_name, type(stmt).__name__, stmt.lineno))
        elif isinstance(stmt, (ast.With, ast.AsyncWith)):
            _collect_body_control_flow(stmt.body, filename, test_name, out)
        elif isinstance(stmt, ast.Try):
            _collect_body_control_flow(stmt.body, filename, test_name, out)
            _collect_body_control_flow(stmt.orelse, filename, test_name, out)
            _collect_body_control_flow(stmt.finalbody, filename, test_name, out)
            for handler in stmt.handlers:
                out.append((filename, test_name, 'ExceptHandler', handler.lineno))


def audit_e2e_source(source: str, filename: str) -> tuple[list[str], list[tuple[str, str, str, int]]]:
    """Return `(hard_violations, top_level_control_flow)` for a `tests/e2e/test_*.py` file."""
    tree = ast.parse(source, filename=filename)
    hard_violations: list[str] = []
    control_flow: list[tuple[str, str, str, int]] = []

    for node in ast.walk(tree):
        if isinstance(node, ast.Import):
            for alias in node.names:
                if alias.name == 'time' or alias.name.startswith('time.'):
                    hard_violations.append(
                        f'{filename}:{node.lineno}: forbidden `import {alias.name}` (use polling expectations, never sleeps)'
                    )
        elif isinstance(node, ast.ImportFrom):
            if node.module == 'time':
                hard_violations.append(
                    f'{filename}:{node.lineno}: forbidden `from time import ...` (use polling expectations, never sleeps)'
                )
        elif isinstance(node, ast.While):
            hard_violations.append(
                f'{filename}:{node.lineno}: forbidden `while` loop (use `case.expect*` or `driver.eventually`)'
            )
        elif isinstance(node, ast.ExceptHandler):
            hard_violations.append(
                f'{filename}:{node.lineno}: forbidden `except` handler (never swallow failures or use fallback selectors; `try/finally` is permitted for input release)'
            )
        elif isinstance(node, ast.Call):
            callee = _dotted_name(node.func)
            if callee in FORBIDDEN_SLEEP_CALLS or callee.endswith('.sleep'):
                hard_violations.append(
                    f'{filename}:{node.lineno}: forbidden sleep call `{callee}(...)`'
                )
            if callee in {'pytest.skip', 'pytest.xfail'} or callee.startswith('pytest.mark.skip') or callee == 'pytest.mark.xfail':
                hard_violations.append(
                    f'{filename}:{node.lineno}: forbidden skip/xfail call `{callee}(...)`'
                )

    for node in tree.body:
        if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)) and node.name.startswith('test_'):
            for dec in node.decorator_list:
                target = dec.func if isinstance(dec, ast.Call) else dec
                name = _dotted_name(target)
                tail = name.rsplit('.', 1)[-1]
                if tail in FORBIDDEN_SKIP_ATTRS:
                    hard_violations.append(
                        f'{filename}:{dec.lineno}: forbidden skip/xfail decorator `@{name}` on `{node.name}`'
                    )
            _collect_body_control_flow(node.body, filename, node.name, control_flow)

    return hard_violations, control_flow


def test_e2e_workflows_are_straight_line_and_deterministic():
    test_files = sorted(E2E_DIR.glob('test_*.py'))
    assert test_files, f'expected E2E test_*.py files in {E2E_DIR}'

    all_hard_violations: list[str] = []
    found_control_flow: set[tuple[str, str, str]] = set()
    control_flow_locations: list[str] = []

    for path in test_files:
        hard, ctrl = audit_e2e_source(path.read_text(encoding='utf-8'), path.name)
        all_hard_violations.extend(hard)
        for filename, test_name, kind, lineno in ctrl:
            found_control_flow.add((filename, test_name, kind))
            control_flow_locations.append(f'{filename}:{lineno}: {test_name} uses `{kind}`')

    assert not all_hard_violations, (
        'E2E workflow hygiene violations:\n' + '\n'.join(all_hard_violations)
    )

    unexpected = sorted(found_control_flow - EXISTING_TOP_LEVEL_CONTROL_FLOW)
    retired = sorted(EXISTING_TOP_LEVEL_CONTROL_FLOW - found_control_flow)
    assert not unexpected and not retired, (
        'Top-level control flow in tests/e2e/test_*.py drifted from EXISTING_TOP_LEVEL_CONTROL_FLOW:\n'
        f'  Unexpected (keep test bodies straight-line): {unexpected}\n'
        f'  Retired (remove from allowlist): {retired}\n'
        f'  All observed: {control_flow_locations}'
    )


def test_e2e_hygiene_checker_catches_banned_constructs():
    bad_source = '''
import time
import pytest

@pytest.mark.skip(reason="not allowed")
def test_bad(case):
    time.sleep(1)
    while True:
        break
    try:
        case.key("enter")
    except RuntimeError:
        pass
    if True:
        case.key("escape")
    for x in [1, 2]:
        case.key("a")
'''
    hard, ctrl = audit_e2e_source(bad_source, 'synthetic.py')
    joined = '\n'.join(hard)
    assert 'import time' in joined
    assert 'forbidden sleep call' in joined
    assert 'forbidden `while` loop' in joined
    assert 'forbidden `except` handler' in joined
    assert 'forbidden skip/xfail decorator' in joined
    ctrl_kinds = {kind for _, _, kind, _ in ctrl}
    assert {'While', 'ExceptHandler', 'If', 'For'}.issubset(ctrl_kinds)


def test_e2e_hygiene_checker_allows_step_and_try_finally():
    good_source = '''
def test_good(case):
    case.launch('files', case.work)
    try:
        with case.step('verify result'):
            case.expect('done')
    finally:
        case.quit()
'''
    hard, ctrl = audit_e2e_source(good_source, 'synthetic.py')
    assert hard == []
    assert ctrl == []
