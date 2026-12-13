use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use zgui::prelude::NodeRef;
use zgui::reactive::{Owner, UnsyncCallback};

use super::{Event, Preferences, Terminal, sync_from_service};
use crate::app::Gds;
use crate::appearance::theme;
use crate::service::task_manager::Supervisor;
use crate::service::terminal::{Session, SpawnOptions};

fn posix_shell() -> PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|path| path.join("sh"))
        .chain([PathBuf::from("/bin/sh")])
        .find(|path| path.is_absolute() && path.is_file())
        .expect("POSIX shell")
}

#[test]
fn installed_themes_reach_starting_and_hidden_terminals_without_paint() {
    zgui::reactive::install().expect("install zgui reactive runtime");
    let supervisor = Supervisor::new(false).expect("test Tokio supervisor");
    let directory = tempfile::tempdir().expect("terminal query directory");
    let owner = Owner::new();
    let runtime = supervisor
        .scope()
        .runtime_handle()
        .expect("supervisor runtime handle")
        .clone();

    owner.with(|| {
        let gds = Gds::install(supervisor.scope());
        gds.appearance()
            .theme()
            .apply(&theme::Appearance {
                source: theme::Source::Builtin,
                ..theme::Appearance::default()
            })
            .expect("initial theme");

        let shell = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .map(|path| path.join("sh"))
            .chain([PathBuf::from("/bin/sh")])
            .find(|path| path.is_absolute() && path.is_file())
            .expect("POSIX shell");

        let preferences = Preferences {
            shell: Some(shell),
            shell_args: vec![
                "-c".into(),
                r"stty -echo -icanon min 1 time 0
read go
printf '\033]10;?\033\\'
dd bs=1 count=25 of=first.reply 2>/dev/null
printf '\033]2;first\033\\'
read go
printf '\033]10;?\033\\'
dd bs=1 count=25 of=second.reply 2>/dev/null
printf '\033]2;second\033\\'
"
                .into(),
            ],
            ..Default::default()
        };

        let terminal = Terminal::spawn(
            SpawnOptions {
                cwd: directory.path().to_owned(),
                ..SpawnOptions::default()
            },
            preferences,
            &gds.tasks().scope(),
        )
        .expect("spawn hidden terminal");

        let first = install_and_expect(&gds, theme::ModePreference::Light);
        let session = runtime
            .block_on(terminal.ready())
            .expect("background launch completed");
        session.write(b"go\n").expect("first query");
        assert_reply(&runtime, &session, directory.path(), "first", &first);

        let second = install_and_expect(&gds, theme::ModePreference::Dark);
        assert_ne!(first, second, "fixture must change the queried theme role");
        session.write(b"go\n").expect("second query");
        assert_reply(&runtime, &session, directory.path(), "second", &second);

        runtime.block_on(terminal.shutdown());
    });
    owner.cleanup();
}

fn install_and_expect(gds: &Gds, mode: theme::ModePreference) -> String {
    gds.appearance()
        .theme()
        .apply(&theme::Appearance {
            source: theme::Source::Builtin,
            mode,
            ..Default::default()
        })
        .expect("install theme");
    zgui::reactive::flush();
    let colors = crate::ui::terminal::palette::Palette::current().query_colors();
    let color = colors[alacritty_terminal::vte::ansi::NamedColor::Foreground as usize];
    format!(
        "\x1b]10;rgb:{0:02x}{0:02x}/{1:02x}{1:02x}/{2:02x}{2:02x}\x1b\\",
        color.r, color.g, color.b
    )
}

fn assert_reply(
    runtime: &tokio::runtime::Handle,
    session: &Session,
    directory: &Path,
    name: &str,
    expected: &str,
) {
    let mut updates = session.updates();
    runtime
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(5), async {
                while session.title().as_deref() != Some(name) {
                    updates
                        .changed()
                        .await
                        .expect("terminal updates channel stayed open");
                }
            })
            .await
        })
        .expect("query timed out");
    let reply = std::fs::read_to_string(directory.join(format!("{name}.reply")))
        .expect("PTY color response");
    assert_eq!(reply, expected);
}

#[test]
fn shutdown_skips_disposed_child_owner_callbacks_without_panicking() {
    zgui::reactive::install().expect("install zgui reactive runtime");
    let supervisor = Supervisor::new(false).expect("test Tokio supervisor");
    let directory = tempfile::tempdir().expect("tempdir");
    let runtime = supervisor
        .scope()
        .runtime_handle()
        .expect("supervisor runtime handle")
        .clone();
    let root_owner = Owner::new();

    root_owner.with(|| {
        let terminal = Terminal::spawn(
            SpawnOptions {
                cwd: directory.path().to_owned(),
                ..SpawnOptions::default()
            },
            Preferences {
                shell: Some(posix_shell()),
                shell_args: vec!["-c".into(), "read go; exit 7".into()],
                ..Default::default()
            },
            &supervisor.scope(),
        )
        .expect("spawn terminal");

        let session = runtime
            .block_on(terminal.ready())
            .expect("terminal session ready");
        sync_from_service(&terminal.0);

        let disposed_calls = Rc::new(Cell::new(0_usize));
        let child_owner = root_owner.child();
        child_owner.with(|| {
            let counter = Rc::clone(&disposed_calls);
            terminal.on_event(UnsyncCallback::new(move |_| {
                counter.set(counter.get() + 1);
            }));
        });

        let live_events = Rc::new(RefCell::new(Vec::new()));
        let events_sink = Rc::clone(&live_events);
        terminal.on_event(UnsyncCallback::new(move |event| {
            events_sink.borrow_mut().push(event);
        }));

        // Dispose the child scope before the status transition is observed by Terminal.
        child_owner.cleanup();

        // Trigger an Exited status transition without flushing the UI reactive executor,
        // so `Terminal::shutdown` observes `Running -> Exited` synchronously.
        session.write(b"go\n").expect("trigger shell exit");
        runtime.block_on(session.wait_stopped());

        runtime.block_on(terminal.shutdown());

        assert_eq!(
            disposed_calls.get(),
            0,
            "disposed child Owner callback must be skipped cleanly"
        );
        let observed_events = live_events.borrow();
        assert!(
            matches!(
                observed_events.as_slice(),
                [Event::Closed(Some(7) | None), Event::Changed]
            ),
            "live Owner callback must still observe final shutdown transition: {observed_events:?}"
        );
    });
    root_owner.cleanup();
}

#[test]
fn shutdown_after_root_owner_cleanup_completes_without_panicking() {
    zgui::reactive::install().expect("install zgui reactive runtime");
    let supervisor = Supervisor::new(false).expect("test Tokio supervisor");
    let directory = tempfile::tempdir().expect("tempdir");
    let runtime = supervisor
        .scope()
        .runtime_handle()
        .expect("supervisor runtime handle")
        .clone();
    let root_owner = Owner::new();

    let terminal = root_owner.with(|| {
        let terminal = Terminal::spawn(
            SpawnOptions {
                cwd: directory.path().to_owned(),
                ..SpawnOptions::default()
            },
            Preferences {
                shell: Some(posix_shell()),
                shell_args: vec!["-c".into(), "read go; exit 0".into()],
                ..Default::default()
            },
            &supervisor.scope(),
        )
        .expect("spawn terminal");

        terminal.on_event(UnsyncCallback::new(|_| {}));
        terminal
    });

    let session = runtime
        .block_on(terminal.ready())
        .expect("terminal session ready");
    sync_from_service(&terminal.0);

    session.write(b"go\n").expect("trigger shell exit");
    runtime.block_on(session.wait_stopped());

    // Cleaning up the root owner disposes both `TerminalInner.owner` and the registered
    // `UnsyncCallback` before `Terminal::shutdown` runs (mirroring window teardown order).
    root_owner.cleanup();
    runtime.block_on(terminal.shutdown());
}

#[test]
fn remounting_with_same_node_ref_preserves_incoming_focus_registration() {
    zgui::reactive::install().expect("install zgui reactive runtime");
    let supervisor = Supervisor::new(false).expect("test Tokio supervisor");
    let directory = tempfile::tempdir().expect("tempdir");
    let runtime = supervisor
        .scope()
        .runtime_handle()
        .expect("supervisor runtime handle")
        .clone();
    let root_owner = Owner::new();

    root_owner.with(|| {
        let terminal = Terminal::spawn(
            SpawnOptions {
                cwd: directory.path().to_owned(),
                ..SpawnOptions::default()
            },
            Preferences {
                shell: Some(posix_shell()),
                shell_args: vec!["-c".into(), "read go".into()],
                ..Default::default()
            },
            &supervisor.scope(),
        )
        .expect("spawn terminal");

        let shared_ref = NodeRef::new();
        let outgoing_guard = terminal.register_focus_target(shared_ref);
        assert!(terminal.focus_target_node() == Some(shared_ref));

        // Incoming TerminalView mounts with the exact same `NodeRef` before outgoing cleanup runs.
        let incoming_guard = terminal.register_focus_target(shared_ref);
        assert!(terminal.focus_target_node() == Some(shared_ref));

        // Outgoing view cleans up: must NOT clear the incoming registration even though the
        // `NodeRef` is identical.
        drop(outgoing_guard);
        assert!(
            terminal.focus_target_node() == Some(shared_ref),
            "outgoing cleanup must not clear an incoming registration sharing the same NodeRef"
        );

        // Once the incoming view unmounts, its matching token clears the focus target cleanly.
        drop(incoming_guard);
        assert!(terminal.focus_target_node().is_none());

        runtime.block_on(terminal.shutdown());
    });
    root_owner.cleanup();
}
