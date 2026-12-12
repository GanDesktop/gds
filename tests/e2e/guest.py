"""Small SSH endpoint for OS fixtures and AT-SPI. Never calls GDS internals."""

import base64
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
import time


FREEBSD = sys.platform.startswith('freebsd')


def desktop_environment():
    env = os.environ.copy()
    if FREEBSD:
        pid = subprocess.check_output(['pgrep', '-u', str(os.getuid()), '-x', 'plasmashell'],
                                      text=True).strip()
        info = json.loads(subprocess.check_output(['procstat', '--libxo', 'json', '-e', pid]))
        session = dict(value.split('=', 1)
                       for value in info['procstat']['environment'][pid]['environment'])
        keys = ('DISPLAY', 'XAUTHORITY', 'WAYLAND_DISPLAY', 'XDG_RUNTIME_DIR',
                'XDG_CURRENT_DESKTOP', 'XDG_SESSION_TYPE', 'DBUS_SESSION_BUS_ADDRESS')
        env.update({key: session[key] for key in keys if key in session})
        return env
    for line in subprocess.check_output(['systemctl', '--user', 'show-environment'], text=True).splitlines():
        key, _, value = line.partition('=')
        env[key] = value
    env['XDG_RUNTIME_DIR'] = f'/run/user/{os.getuid()}'
    env['DBUS_SESSION_BUS_ADDRESS'] = f'unix:path={env["XDG_RUNTIME_DIR"]}/bus'
    return env


def atspi():
    import gi
    gi.require_version('Atspi', '2.0')
    from gi.repository import Atspi
    Atspi.set_timeout(1500, 3000)
    return Atspi


def application(pid):
    spi = atspi()
    desktop = spi.get_desktop(0)
    for index in range(desktop.get_child_count()):
        app = desktop.get_child_at_index(index)
        if app.get_process_id() == pid:
            return app
    return None


def walk(node):
    if node is None:
        return
    yield node
    for index in range(node.get_child_count()):
        yield from walk(node.get_child_at_index(index))


def snapshot(pid):
    spi = atspi()
    nodes = []
    for node in walk(application(pid)):
        component = node.get_component_iface()
        bounds = component.get_extents(spi.CoordType.WINDOW) if component else None
        text = node.get_text_iface()
        nodes.append({
            'role': node.get_role_name(), 'name': node.get_name(),
            'description': node.get_description(),
            'text': spi.Text.get_text(node, 0, -1) if text else '',
            'states': [state.value_nick for state in node.get_state_set().get_states()],
            'bounds': [bounds.x, bounds.y, bounds.width, bounds.height] if bounds else None,
        })
    return nodes


def external_dialog_ready(pid, contains=None):
    spi = atspi()
    desktop = spi.get_desktop(0)
    for index in range(desktop.get_child_count()):
        app = desktop.get_child_at_index(index)
        if not app or app.get_process_id() == pid:
            continue
        for child_index in range(app.get_child_count()):
            window = app.get_child_at_index(child_index)
            if not window:
                continue
            role = window.get_role_name()
            states = {state.value_nick for state in window.get_state_set().get_states()}
            if role not in ('frame', 'dialog', 'file chooser') or 'active' not in states or 'showing' not in states:
                continue
            has_focused = False
            has_match = contains is None
            for node in walk(window):
                node_states = {state.value_nick for state in node.get_state_set().get_states()}
                if 'showing' not in node_states:
                    continue
                if 'focused' in node_states:
                    has_focused = True
                if not has_match:
                    name = node.get_name() or ''
                    text_iface = node.get_text_iface()
                    value = spi.Text.get_text(node, 0, -1) if text_iface else ''
                    if contains in name or contains in value:
                        has_match = True
                if has_focused and has_match:
                    return True
    return False


def find(pid, query):
    matches = [node for node in walk(application(pid))
               if all(getattr(node, f'get_{key}')() == value for key, value in query.items())]
    if len(matches) != 1:
        raise RuntimeError(f'Expected one accessible {query}, found {len(matches)}')
    return matches[0]


def action(args):
    node = find(args['pid'], args['query'])
    if args.get('focus'):
        return node.get_component_iface().grab_focus()
    # A file label is inside an actionable table row. Resolve by semantics, not row index.
    while node:
        interface = node.get_action_iface()
        if interface and interface.get_n_actions():
            return interface.do_action(0)
        node = node.get_parent()
    raise RuntimeError(f'No accessible action for {args["query"]}')


def initialize(root):
    for name in ('home', 'config', 'data', 'cache', 'state', 'work', 'logs'):
        (root / name).mkdir(parents=True, exist_ok=True)


def process_stat(pid):
    if FREEBSD:
        result = subprocess.run(['ps', '-p', str(pid), '-o', 'lstart=', '-o', 'stat='],
                                text=True, capture_output=True)
        if result.returncode == 1 and not result.stdout and not result.stderr:
            return None
        result.check_returncode()
        start, status = result.stdout.strip().rsplit(None, 1)
        return start, status
    try:
        stat = Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()
    except FileNotFoundError:
        return None
    return stat[19], stat[0]


def supervise(args):
    root = Path(args['root'])
    initialize(root)
    env = desktop_environment()
    env.update(HOME=str(root / 'home'), XDG_CONFIG_HOME=str(root / 'config'),
               XDG_DATA_HOME=str(root / 'data'), XDG_CACHE_HOME=str(root / 'cache'),
               XDG_STATE_HOME=str(root / 'state'), LANG='en_US.UTF-8', LANGUAGE='en',
               LC_ALL='en_US.UTF-8', LIBGL_ALWAYS_SOFTWARE='1')
    # Prevent inheriting an unrelated shell's DISPLAY or Nix driver override.
    env.pop('VK_DRIVER_FILES', None)
    env.pop('VK_ICD_FILENAMES', None)
    stem = root / 'logs' / args['label']
    stdin = open(args['stdin'], 'rb') if args.get('stdin') else subprocess.DEVNULL
    try:
        with stem.with_suffix('.stdout').open('wb') as out, stem.with_suffix('.stderr').open('wb') as err:
            process = subprocess.Popen(args['argv'], env=env, cwd=root / 'work', stdin=stdin,
                                       stdout=out, stderr=err, start_new_session=True)
    finally:
        if stdin is not subprocess.DEVNULL:
            stdin.close()
    stat = process_stat(process.pid)
    identity = {'pid': process.pid, 'start': stat[0] if stat else None}
    temporary = stem.with_suffix('.pid.tmp')
    temporary.write_text(json.dumps(identity))
    temporary.replace(stem.with_suffix('.pid.json'))
    code = process.wait()
    stem.with_suffix('.exit.json').write_text(json.dumps({'code': code}))


def launch(args):
    root = Path(args['root'])
    initialize(root)
    stem = root / 'logs' / args['label']
    spec = stem.with_suffix('.launch.json')
    spec.write_text(json.dumps(args))
    with stem.with_suffix('.supervisor.log').open('wb') as log:
        monitor = subprocess.Popen([sys.executable, __file__, '--supervise', str(spec)],
                                   stdin=subprocess.DEVNULL, stdout=log, stderr=log, start_new_session=True)
    deadline = time.monotonic() + 10
    identity = stem.with_suffix('.pid.json')
    while not identity.exists():
        if monitor.poll() is not None or time.monotonic() > deadline:
            raise RuntimeError(stem.with_suffix('.supervisor.log').read_text())
        time.sleep(0.02)
    return json.loads(identity.read_text())


def stop(args):
    pid = args['pid']
    stat = process_stat(pid)
    if stat and stat[0] == args['start']:
        os.killpg(pid, signal.SIGTERM)
    return True


def files(root):
    result = {}
    for path in sorted(root.rglob('*')):
        item = {'mode': oct(path.lstat().st_mode)}
        if path.is_symlink():
            item['link'] = os.readlink(path)
        elif path.is_file():
            with path.open('rb') as source:
                item.update(size=path.stat().st_size, sha256=hashlib.file_digest(source, 'sha256').hexdigest())
        result[str(path.relative_to(root))] = item
    return result


def image_info(path):
    from PIL import Image
    with Image.open(path) as source:
        rgba = source.convert('RGBA')
        return {'size': list(source.size), 'format': source.format,
                'pixels': hashlib.sha256(rgba.tobytes()).hexdigest()}


def portal_override(chooser):
    """Temporarily point an installed xdg-desktop-portal-gds service at the tested bundle."""
    if FREEBSD:
        return False
    env = desktop_environment()
    dropin = Path(env['XDG_RUNTIME_DIR']) / 'systemd/user/xdg-desktop-portal-gds.service.d/gds-e2e.conf'
    if chooser is None:
        if not dropin.exists():
            return False
        dropin.unlink()
        try:
            dropin.parent.rmdir()
        except OSError:
            pass
        subprocess.run(['systemctl', '--user', 'daemon-reload'], env=env, check=True, capture_output=True)
        active = subprocess.run(
            ['systemctl', '--user', 'is-active', 'xdg-desktop-portal-gds.service'],
            env=env, capture_output=True, text=True,
        ).stdout.strip()
        if active == 'active':
            subprocess.run(['systemctl', '--user', 'restart', 'xdg-desktop-portal-gds.service'],
                           env=env, check=True, capture_output=True)
        return True
    info = subprocess.run(
        ['systemctl', '--user', 'show', '-p', 'LoadState', '-p', 'ActiveState', '-p', 'ExecStart',
         'xdg-desktop-portal-gds.service'],
        env=env, capture_output=True, text=True,
    )
    if info.returncode != 0:
        return False
    props = dict(line.partition('=')[0::2] for line in info.stdout.splitlines() if '=' in line)
    if props.get('LoadState') != 'loaded':
        return False
    match = re.search(r'path=([^;\s]+)', props.get('ExecStart', ''))
    if not match:
        return False
    portal_bin = match.group(1)
    dropin.parent.mkdir(parents=True, exist_ok=True)
    dropin.write_text(
        '[Service]\n'
        'Environment=LIBGL_ALWAYS_SOFTWARE=1\n'
        'ExecStart=\n'
        f'ExecStart={portal_bin} --file-chooser {chooser}\n'
    )
    subprocess.run(['systemctl', '--user', 'daemon-reload'], env=env, check=True, capture_output=True)
    if props.get('ActiveState') == 'active':
        subprocess.run(['systemctl', '--user', 'restart', 'xdg-desktop-portal-gds.service'],
                       env=env, check=True, capture_output=True)
    return True


def execute(op, args):
    if op == 'environment':
        from PIL import __version__ as pillow_version
        env = desktop_environment()
        os.environ.update(env)
        spi = atspi()
        import gi
        gi.require_version('Gio', '2.0')
        from gi.repository import Gio, GLib
        bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
        files_running = bus.call_sync('org.freedesktop.DBus', '/org/freedesktop/DBus',
                                      'org.freedesktop.DBus', 'NameHasOwner',
                                      GLib.Variant('(s)', ('io.github.GanDesktop.GdsFiles',)),
                                      None, Gio.DBusCallFlags.NONE, 5000, None).unpack()[0]
        return {'os': Path('/etc/os-release').read_text(), 'kernel': os.uname().release,
                'files_already_running': files_running,
                'uid': os.getuid(), 'desktop': {k: env.get(k) for k in (
                    'WAYLAND_DISPLAY', 'DISPLAY', 'XDG_CURRENT_DESKTOP', 'XDG_SESSION_TYPE')},
                'atspi': spi.get_version(), 'pillow': pillow_version}
    if op == 'session':
        env = desktop_environment()
        os.environ.update(env)
        import gi
        gi.require_version('Gio', '2.0')
        from gi.repository import Gio, GLib
        bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
        old = bus.call_sync('org.a11y.Bus', '/org/a11y/bus', 'org.freedesktop.DBus.Properties',
                            'Get', GLib.Variant('(ss)', ('org.a11y.Status', 'IsEnabled')),
                            None, Gio.DBusCallFlags.NONE, 5000, None).unpack()[0]
        enabled = args.get('enabled', True)
        bus.call_sync('org.a11y.Bus', '/org/a11y/bus', 'org.freedesktop.DBus.Properties',
                      'Set', GLib.Variant('(ssv)', ('org.a11y.Status', 'IsEnabled', GLib.Variant('b', enabled))),
                      None, Gio.DBusCallFlags.NONE, 5000, None)
        if enabled and not FREEBSD:
            subprocess.run(['sudo', '-n', 'loginctl', 'unlock-sessions'], check=True, capture_output=True)
            if shutil.which('umbriel'):
                subprocess.run(['umbriel', 'msg', 'overview-close'], env=env, capture_output=True)
        return old
    if op == 'portal_override':
        return portal_override(args.get('chooser'))
    if op == 'init':
        initialize(Path(args['root']))
        return True
    if op == 'launch':
        return launch(args)
    if op == 'stop':
        return stop(args)
    if op == 'alive':
        stat = process_stat(args['pid'])
        return bool(stat and not stat[1].startswith('Z'))
    if op == 'snapshot':
        os.environ.update(desktop_environment())
        return snapshot(args['pid'])
    if op == 'external_dialog_ready':
        os.environ.update(desktop_environment())
        return external_dialog_ready(args['pid'], args.get('contains'))
    if op == 'action':
        os.environ.update(desktop_environment())
        return action(args)
    if op == 'write':
        path = Path(args['path'])
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(base64.b64decode(args['data']))
        return True
    if op == 'mkdir':
        Path(args['path']).mkdir(parents=True, exist_ok=True)
        return True
    if op == 'read':
        return base64.b64encode(Path(args['path']).read_bytes()).decode()
    if op == 'sha256':
        with Path(args['path']).open('rb') as source:
            return hashlib.file_digest(source, 'sha256').hexdigest()
    if op == 'exists':
        return Path(args['path']).exists()
    if op == 'is_dir':
        return Path(args['path']).is_dir()
    if op == 'unlink':
        Path(args['path']).unlink()
        return True
    if op == 'chmod':
        Path(args['path']).chmod(args['mode'])
        return True
    if op == 'utime':
        mtime = float(args['mtime'])
        os.utime(args['path'], (mtime, mtime))
        return True
    if op == 'files':
        return files(Path(args['root']))
    if op == 'image':
        return image_info(args['path'])
    if op == 'clipboard':
        cmd = ['wl-paste', '--no-newline']
        if args.get('mime'):
            cmd.extend(['--type', args['mime']])
        data = subprocess.check_output(cmd, env=desktop_environment(), timeout=10)
        return base64.b64encode(data).decode()
    if op == 'screenshot':
        data = subprocess.check_output(['grim', '-'], env=desktop_environment(), timeout=15)
        return base64.b64encode(data).decode()
    raise ValueError(f'Unknown operation: {op}')


if __name__ == '__main__':
    if len(sys.argv) > 1 and sys.argv[1] == '--supervise':
        supervise(json.loads(Path(sys.argv[2]).read_text()))
        sys.exit(0)
    try:
        request = json.load(sys.stdin)
        print(json.dumps({'ok': True, 'result': execute(request['op'], request.get('args', {}))}))
    except Exception as error:
        print(json.dumps({'ok': False, 'error': f'{type(error).__name__}: {error}'}))
        sys.exit(1)
