"""Independent user tasks. Setup and OS assertions never perform the tested operation."""

import base64
import json

import pytest

pytestmark = pytest.mark.files


def test_F01_navigation_and_history(case):
    case.write('inbox/report.txt', 'report\n')
    case.write('destination/receipt.txt', 'receipt\n')
    case.launch('files', case.work)
    case.select('inbox')
    case.key('enter')
    case.expect('report.txt')
    case.key('alt+up')
    case.expect('destination')
    case.navigate('destination')
    case.expect('receipt.txt')
    case.key('alt+left')
    case.expect('inbox')
    case.key('alt+right')
    case.expect('receipt.txt')
    case.expect_file('inbox/report.txt', 'report\n')


def test_F02_filter_and_hidden_files(case):
    case.write('report.txt', 'selected payload')
    case.write('other.txt', 'unrelated payload')
    case.write('.hidden.txt', 'hidden payload')
    case.write('nested/report-only-inside.txt', 'not recursive')
    case.launch('files', case.work)
    case.expect('report.txt')
    case.expect('.hidden.txt', present=False)
    case.key('ctrl+f')
    case.expect_entry()
    case.type('report')
    case.expect('other.txt', present=False)
    case.expect('report-only-inside.txt', present=False)
    case.expect('report.txt')
    case.key('ctrl+a')
    case.key('backspace')
    case.key('escape')
    case.expect('other.txt')
    case.key('ctrl+h')
    case.expect('.hidden.txt')
    case.expect_file('other.txt', 'unrelated payload')


def test_F06_F10_create_rename_undo_redo(case):
    case.write('original.txt', 'original payload\n')
    case.launch('files', case.work)
    case.select('original.txt')
    case.key('f2')
    case.expect('Cancel', 'button')
    case.key('ctrl+a')
    case.type('renamed.txt')
    case.key('enter')
    case.expect('renamed.txt')
    case.expect_file('renamed.txt', 'original payload\n')
    case.expect_file('original.txt', exists=False)
    case.key('ctrl+z')
    case.expect('original.txt')
    case.expect_file('original.txt', 'original payload\n')
    case.key('ctrl+shift+z')
    case.expect('renamed.txt')
    case.key('ctrl+shift+n')
    case.expect('Cancel', 'button')
    case.type('new folder')
    case.key('enter')
    case.expect('new folder')
    case.expect_directory('new folder')
    case.select('renamed.txt')
    case.key('f2')
    case.expect('Cancel', 'button')
    case.type('discarded')
    case.key('escape')
    case.expect_file('renamed.txt', 'original payload\n')
    case.expect_file('discarded', exists=False)


def test_F07_copy_then_move_through_desktop_clipboard(case):
    case.write('inbox/report.txt', 'payload to preserve')
    case.write('inbox/nested/empty.txt', '')
    case.mkdir('destination')
    case.mkdir('archive')
    case.launch('files', case.path('inbox'))
    case.expect('report.txt')
    case.key('ctrl+a')
    case.key('ctrl+c')
    case.navigate('destination')
    case.expect('destination', 'button')
    case.key('ctrl+v')
    case.expect('report.txt')
    case.expect_file('destination/report.txt', 'payload to preserve')
    case.expect_file('destination/nested/empty.txt', '')
    case.expect_file('inbox/report.txt', 'payload to preserve')
    case.expect_file('inbox/nested/empty.txt', '')
    case.key('ctrl+a')
    case.key('ctrl+x')
    case.navigate('archive')
    case.expect('archive', 'button')
    case.key('ctrl+v')
    case.expect('report.txt')
    case.expect_file('archive/report.txt', 'payload to preserve')
    case.expect_file('archive/nested/empty.txt', '')
    case.expect_file('destination/report.txt', exists=False)
    case.expect_file('destination/nested', exists=False)


def test_F08_conflict_cancel_protects_existing_data(case):
    case.write('source/report.txt', 'new data')
    case.write('destination/report.txt', 'existing data')
    case.launch('files', case.path('source'))
    case.select('source/report.txt')
    case.key('ctrl+c')
    case.navigate('destination')
    case.expect('destination', 'button')
    case.key('ctrl+v')
    case.expect(role='dialog')
    case.key('escape')
    case.expect(role='dialog', present=False)
    case.expect_file('source/report.txt', 'new data')
    case.expect_file('destination/report.txt', 'existing data')


def test_F09_trash_restore_and_permanent_delete(case):
    case.write('disposable.txt', 'recoverable payload')
    case.launch('files', case.work)
    case.select('disposable.txt')
    case.key('delete')
    case.expect('disposable.txt', present=False)
    case.expect_file('disposable.txt', exists=False)
    case.key('ctrl+z')
    case.expect('disposable.txt')
    case.expect_file('disposable.txt', 'recoverable payload')
    case.select('disposable.txt')
    case.key('shift+delete')
    case.expect('Cancel', 'button')
    case.key('escape')
    case.expect('Cancel', 'button', present=False)
    case.expect_file('disposable.txt', 'recoverable payload')
    case.key('shift+delete')
    case.expect('Cancel', 'button')
    case.activate('Delete permanently (1 item)', 'button')
    case.expect_file('disposable.txt', exists=False)
    case.expect('disposable.txt', present=False)
    case.expect_empty_trash()


def test_F12_external_changes_are_visible(case):
    case.write('original.txt', 'original')
    case.launch('files', case.work)
    case.expect('original.txt')
    case.write('external download.txt', 'created outside Files')
    case.expect('external download.txt')
    case.desktop.call('unlink', path=case.path('original.txt'))
    case.expect('original.txt', present=False)
    case.expect_file('external download.txt', 'created outside Files')


def test_F03_F05_grid_view_survives_restart(case):
    case.write('visible.txt', 'persistent payload')
    case.launch('files', case.work)
    case.expect('visible.txt', 'label')
    case.key('ctrl+g')
    case.expect('visible.txt', 'list item')
    case.quit()
    case.launch('files', case.work)
    case.expect('visible.txt', 'list item')
    case.expect_file('visible.txt', 'persistent payload')


def test_F04_tabs_keep_independent_locations(case):
    case.write('inbox/report.txt', 'inbox')
    case.write('destination/receipt.txt', 'destination')
    case.launch('files', case.path('inbox'))
    case.expect('report.txt')
    case.key('ctrl+n')
    case.navigate('destination')
    case.expect('receipt.txt')
    case.key('ctrl+shift+tab')
    case.expect('report.txt')
    case.expect('receipt.txt', present=False)
    case.key('ctrl+tab')
    case.expect('receipt.txt')
    case.key('ctrl+w')
    case.expect('report.txt')


def test_F17_picker_returns_selected_path(case):
    case.write('attachment.txt', 'attachment')
    case.launch('files', '--pick-file', case.work)
    case.select('attachment.txt')
    case.key('enter')
    from driver import eventually
    eventually(lambda: case.desktop.call('alive', pid=case.pid), lambda alive: not alive, 'picker exits')
    result = json.loads(case.desktop.read(case.root + f'/logs/{case.label}.stdout'))
    assert result == {'path': case.path('attachment.txt'), 'read_only': False, 'filter_index': 0}
    case.expect_exit(0)
    case.expect_file('attachment.txt', 'attachment')


def test_F19_terminal_writes_in_current_directory(case):
    case.write('context.txt', 'terminal context')
    case.launch('files', case.work)
    case.expect('context.txt')
    case.key('f4')
    case.expect('Hide terminal', 'toggle button')
    case.type('pwd > terminal-directory.txt\n')
    case.expect_file('terminal-directory.txt', case.work + '\n')
    case.expect('terminal-directory.txt')


def test_F24_permission_failure_preserves_source(case):
    case.write('source/report.txt', 'source must survive')
    case.mkdir('locked')
    case.mkdir('writable')
    case.desktop.call('chmod', path=case.path('locked'), mode=0o555)
    case.launch('files', case.path('source'))
    case.select('source/report.txt')
    case.key('ctrl+c')
    case.navigate('locked')
    case.expect('locked', 'button')
    case.key('ctrl+v')
    case.expect(contains='1 failed', role='notification')
    case.expect_file('source/report.txt', 'source must survive')
    case.expect_file('locked/report.txt', exists=False)
    case.navigate('writable')
    case.expect('writable', 'button')
    case.key('ctrl+v')
    case.expect('report.txt')
    case.expect_file('writable/report.txt', 'source must survive')


def test_F13_unicode_and_reserved_characters_keep_identity(case):
    case.write('中文 %?#.txt', 'Unicode path payload')
    case.write('unrelated.txt', 'untouched')
    case.launch('files', case.work)
    case.select('中文 %?#.txt')
    case.key('f2')
    case.expect('Cancel', 'button')
    case.key('ctrl+a')
    case.type('-renamed.txt')
    case.key('enter')
    case.expect('-renamed.txt')
    case.expect_file('-renamed.txt', 'Unicode path payload')
    case.expect_file('中文 %?#.txt', exists=False)
    case.expect_file('unrelated.txt', 'untouched')


def test_F25_js_plugins_and_scripts(case):
    plugin_dir = case.root + '/config/gds/app/files/plugins'
    script_dir = case.root + '/config/gds/app/files/scripts'
    plugin_path = plugin_dir + '/e2e-tools.js'
    hot_plugin_path = plugin_dir + '/e2e-hot.js'
    script_path = script_dir + '/mark-script.sh'

    plugin_source = """export default {
  apiVersion: 1,
  id: "e2e-tools",
  name: "E2E Tools",
  actions: [
    {
      id: "prompt-sidecar",
      label: "Prompt Sidecar",
      placement: "top_level",
      async when(ctx, probe) {
        return (
          ctx.surface === "selection" &&
          ctx.items.length === 1 &&
          ctx.items[0].path !== null &&
          (await probe.fs.exists(ctx.items[0].path))
        );
      },
      async run(ctx, api) {
        const file = ctx.items[0];
        if (!file?.path) return;
        const note = await api.ui.prompt({
          title: "Sidecar Note",
          defaultValue: "draft",
        });
        if (!note) return;
        await api.fs.writeText(file.path + ".note", note);
        api.ui.notify("Saved sidecar note", { level: "success" });
      },
    },
  ],
  providers: [
    {
      id: "content-stamp",
      placement: "top_level",
      when: (ctx) => ctx.surface === "selection" && ctx.items.length === 1 && ctx.items[0].path !== null,
      async resolve(ctx, probe) {
        const file = ctx.items[0];
        if (!file?.path) return null;
        const raw = await probe.fs.readText(file.path, { maxBytes: 256 });
        if (!raw) return null;
        const summary = raw.trim();
        return [
          {
            type: "item",
            id: "stamp-content",
            label: "Stamp From Content",
            async run(_runCtx, api) {
              await api.fs.writeText(file.path + ".stamped", "stamped:" + summary);
            },
          },
        ];
      },
    },
  ],
};
"""
    hot_plugin_source = """export default {
  apiVersion: 1,
  id: "e2e-hot",
  actions: [
    {
      id: "hot-ping",
      label: "Hot Reloaded Action",
      placement: "top_level",
      when: { kinds: ["file"], selection: "single" },
      async run(ctx, api) {
        const file = ctx.items[0];
        if (!file?.path) return;
        await api.fs.writeText(file.path + ".hot", "hot-ok");
      },
    },
  ],
};
"""
    script_source = (
        '#!/bin/sh\n'
        'set -eu\n'
        'printf "%s:%s" "$GDS_FILES_SURFACE" "$(basename "$1")" > "$GDS_FILES_CURRENT_DIR/script-output.txt"\n'
    )

    def write_guest_file(path, text, mode):
        case.desktop.call('write', path=path, data=base64.b64encode(text.encode()).decode())
        case.desktop.call('chmod', path=path, mode=mode)

    write_guest_file(plugin_path, plugin_source, 0o644)
    write_guest_file(script_path, script_source, 0o755)
    case.write('sample.txt', 'hello-plugin\n')

    case.launch('files', case.work)
    case.select('sample.txt')
    case.key('shift+f10')
    case.expect('Prompt Sidecar', 'menu item')
    case.expect('Stamp From Content', 'menu item')
    case.activate('Prompt Sidecar', 'menu item')
    case.expect_entry()
    case.key('ctrl+a')
    case.type('confirmed-note')
    case.key('enter')
    case.expect_file('sample.txt.note', 'confirmed-note')
    case.expect(contains='Saved sidecar note', role='notification')

    case.select('sample.txt')
    case.key('shift+f10')
    case.activate('Stamp From Content', 'menu item')
    case.expect_file('sample.txt.stamped', 'stamped:hello-plugin')

    # Hot-reload: write a new JS plugin while Files is running, then run the script workflow
    # (giving the 150ms watcher debounce plenty of time) before verifying the new menu item.
    write_guest_file(hot_plugin_path, hot_plugin_source, 0o644)

    case.select('sample.txt')
    case.key('shift+f10')
    case.activate('Scripts', 'menu item')
    case.activate('mark-script.sh', 'menu item')
    case.expect_file('script-output.txt', 'selection:sample.txt')

    case.select('sample.txt')
    case.key('shift+f10')
    case.expect('Hot Reloaded Action', 'menu item')
    case.activate('Hot Reloaded Action', 'menu item')
    case.expect_file('sample.txt.hot', 'hot-ok')


def test_F15_recursive_search_and_show_in_containing_folder(case):
    case.write('top.txt', 'root file\n')
    case.write('nested/deep/quarterly_report.txt', 'deep payload\n')
    case.write('nested/deep/sibling.txt', 'sibling payload\n')
    case.launch('files', case.work)
    case.expect('top.txt')

    # Ctrl+Shift+F enters recursive search and finds deeply nested matches.
    case.key('ctrl+shift+f')
    case.expect_entry()
    case.type('quarterly')
    case.expect('quarterly_report.txt')
    case.expect('top.txt', present=False)

    # Escape exits recursive search and immediately restores the root folder view.
    case.key('escape')
    case.expect('top.txt')
    case.expect('quarterly_report.txt', present=False)

    # Re-run recursive search and jump to the hit's containing folder via context menu.
    case.key('ctrl+shift+f')
    case.expect_entry()
    case.type('quarterly')
    case.expect('quarterly_report.txt')
    case.key('enter')
    case.key('shift+f10')
    case.activate('Show in containing folder', 'menu item')
    case.expect('sibling.txt')
    case.expect('quarterly_report.txt')


def test_F16_remote_sftp_move_and_conflict(case):
    import shlex
    from driver import command, eventually

    setup_script = """
import json, os, pwd, shutil, socket, subprocess, sys
from pathlib import Path

ssh_dir = Path(sys.argv[1]) / 'ssh'
ssh_dir.mkdir(parents=True, exist_ok=True)
os.chmod(ssh_dir, 0o700)

sshd = shutil.which('sshd')
for candidate in ('/usr/sbin/sshd', '/usr/bin/sshd'):
    if not sshd and Path(candidate).is_file():
        sshd = candidate
if not sshd:
    raise RuntimeError('sshd not found in guest')

host_key = ssh_dir / 'host_ed25519'
client_key = ssh_dir / 'client_ed25519'
subprocess.run(['ssh-keygen', '-q', '-t', 'ed25519', '-N', '', '-f', str(host_key)], check=True)
subprocess.run(['ssh-keygen', '-q', '-t', 'ed25519', '-N', '', '-f', str(client_key)], check=True)

sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
sock.bind(('127.0.0.1', 0))
port = sock.getsockname()[1]
sock.close()

config = ssh_dir / 'sshd_config'
config.write_text(
    f'Port {port}\\n'
    'ListenAddress 127.0.0.1\\n'
    f'HostKey {host_key}\\n'
    f'PidFile {ssh_dir / "sshd.pid"}\\n'
    f'AuthorizedKeysFile {client_key}.pub\\n'
    'StrictModes no\\n'
    'PubkeyAuthentication yes\\n'
    'PasswordAuthentication no\\n'
    'KbdInteractiveAuthentication no\\n'
    'UsePAM no\\n'
    'Subsystem sftp internal-sftp\\n'
)
user = pwd.getpwuid(os.getuid()).pw_name
print(json.dumps({
    'sshd': sshd,
    'config': str(config),
    'port': port,
    'user': user,
    'client_key': str(client_key),
}))
"""
    info = json.loads(
        command([*case.desktop.ssh, shlex.join(['python3', '-c', setup_script, case.root])])
    )
    sshd_proc = case.desktop.call(
        'launch',
        root=case.root,
        label='ephemeral-sshd',
        argv=[info['sshd'], '-D', '-e', '-f', info['config']],
    )
    case.processes.append(sshd_proc)

    probe_port = (
        "import socket, sys\n"
        "s = socket.socket()\n"
        "try:\n"
        "  s.settimeout(1)\n"
        "  s.connect(('127.0.0.1', int(sys.argv[1])))\n"
        "  print('ready')\n"
        "except OSError:\n"
        "  print('wait')\n"
        "finally:\n"
        "  s.close()\n"
    )
    eventually(
        lambda: command([*case.desktop.ssh, shlex.join(['python3', '-c', probe_port, str(info['port'])])]).strip(),
        lambda status: status == 'ready',
        'ephemeral loopback sshd listening',
    )

    case.write('remote_src/alpha.txt', 'alpha-payload\n')
    case.write('remote_src/conflict.txt', 'new-remote-content\n')
    case.write('remote_dst/conflict.txt', 'old-remote-content\n')
    case.mkdir('local_dst')

    sftp_base = f"sftp://{info['user']}@127.0.0.1:{info['port']}"
    sftp_src = sftp_base + case.path('remote_src')
    sftp_dst = sftp_base + case.path('remote_dst')

    def navigate_uri(uri):
        case.key('ctrl+l')
        case.expect_entry()
        case.key('ctrl+a')
        case.type(uri)
        case.key('enter')

    def select_remote(name):
        case.activate(name, 'label')
        case.expect_state(name, 'selected')

    def wait_connect_form():
        dismissed_keyring = False

        def ready():
            nonlocal dismissed_keyring
            tree = case.tree()
            if any(
                'showing' in n['states'] and n['role'] == 'button' and n['name'] == 'Private key'
                for n in tree
            ):
                return True
            if not dismissed_keyring and not any(
                n['role'] == 'frame' and 'active' in n['states'] for n in tree
            ):
                # Auto-logged-in GNOME sessions leave the login keyring locked; pressing Escape
                # dismisses the system unlock prompt so Files opens its native Connect form.
                case.key('escape')
                dismissed_keyring = True
            return False

        eventually(ready, bool, 'Connect to server form (Private key button)', timeout=20)

    case.launch('files', case.path('local_dst'))
    try:
        navigate_uri(sftp_src)
        wait_connect_form()
        case.activate('Private key', 'button')
        case.fill_entry('Private key', info['client_key'])
        remember = [
            n for n in case.tree()
            if 'showing' in n['states']
            and n['role'] == 'check box'
            and n['name'] == 'Remember credentials in system keyring'
            and 'checked' in n['states']
        ]
        if remember:
            case.activate('Remember credentials in system keyring', 'check box')
        case.activate('Connect', 'button')
        case.activate('Trust this key', 'button')

        case.expect('alpha.txt')
        case.expect('conflict.txt')

        # 1. Same-server atomic Remote -> Remote move (Ctrl+X / Ctrl+V).
        select_remote('alpha.txt')
        case.key('ctrl+x')
        navigate_uri(sftp_dst)
        case.expect('conflict.txt')
        case.key('ctrl+v')
        case.expect('alpha.txt')
        case.expect_file('remote_dst/alpha.txt', 'alpha-payload\n')
        case.expect_file('remote_src/alpha.txt', exists=False)

        # 2. Remote -> Remote move hitting a FileIntoFile conflict -> interactive Replace.
        case.key('alt+left')
        case.expect('conflict.txt')
        select_remote('conflict.txt')
        case.key('ctrl+x')
        case.key('alt+right')
        case.expect('alpha.txt')
        case.key('ctrl+v')
        case.expect(role='dialog')
        case.activate('Replace', 'button')
        case.expect(role='dialog', present=False)
        case.expect_file('remote_dst/conflict.txt', 'new-remote-content\n')
        case.expect_file('remote_src/conflict.txt', exists=False)

        # 3. Cross-end Remote -> Local move (stage, verify, commit, then directly unlink source).
        select_remote('alpha.txt')
        case.key('ctrl+x')
        case.navigate('local_dst')
        case.expect('local_dst', 'button')
        case.key('ctrl+v')
        case.expect('alpha.txt')
        case.expect_file('local_dst/alpha.txt', 'alpha-payload\n')
        case.expect_file('remote_dst/alpha.txt', exists=False)

        # 4. Cross-end Local -> Remote move (upload, verify, then directly unlink local source).
        case.select('local_dst/alpha.txt')
        case.key('ctrl+x')
        case.key('alt+left')
        case.expect('conflict.txt')
        case.key('ctrl+v')
        case.expect('alpha.txt')
        case.expect_file('remote_dst/alpha.txt', 'alpha-payload\n')
        case.expect_file('local_dst/alpha.txt', exists=False)
    finally:
        # Ensure no system keyring unlock dialog stays open if an assertion failed mid-connect.
        try:
            if not any(n['role'] == 'frame' and 'active' in n['states'] for n in case.tree()):
                case.desktop.key('escape')
        except Exception:
            pass
