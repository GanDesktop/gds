use super::*;

#[cfg(target_os = "linux")]
fn cleanup_pid_file(path: &std::path::Path) {
    if let Ok(text) = std::fs::read_to_string(path)
        && let Ok(pid) = text.trim().parse::<i32>()
    {
        let _ = nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(pid),
            nix::sys::signal::Signal::SIGKILL,
        );
    }
}

#[cfg(target_os = "linux")]
fn make_fifo(path: &std::path::Path) {
    nix::unistd::mkfifo(
        path,
        nix::sys::stat::Mode::S_IRUSR | nix::sys::stat::Mode::S_IWUSR,
    )
    .expect("create test FIFO");
}

/// Shell snippet that forks a same-process-group descendant holding inherited
/// stdout/stderr plus `$2` (`alive_fifo`) open, waits for the direct child to
/// exit (becoming a zombie or disappearing from `/proc`), signals readiness by
/// writing its PID to `$1` (`ready_fifo`), and then sleeps.
#[cfg(target_os = "linux")]
const EARLY_EXIT_DESCENDANT_SCRIPT: &str = r#"
parent=$$
(
  exec 3>"$2"
  while [ -r "/proc/$parent/stat" ]; do
    case "$(cat "/proc/$parent/stat" 2>/dev/null)" in
      *") Z "*) break ;;
    esac
  done
  # POSIX $$ still names the parent shell inside a subshell.
  read -r descendant_pid _ < /proc/self/stat
  printf '%s\n' "$descendant_pid" > "$1"
  exec sleep 30
) &
exit 0
"#;

#[cfg(target_os = "linux")]
fn make_descendant_fifos(
    dir: &std::path::Path,
    tag: &str,
) -> (std::path::PathBuf, std::path::PathBuf) {
    let ready = dir.join(format!("ready-{tag}.fifo"));
    let alive = dir.join(format!("alive-{tag}.fifo"));
    make_fifo(&ready);
    make_fifo(&alive);
    (ready, alive)
}

#[cfg(target_os = "linux")]
fn read_descendant_ready(ready: &std::path::Path, alive: &std::path::Path) -> (std::fs::File, i32) {
    // Open alive_fifo before reading ready_fifo so the descendant's `exec 3>"$2"` unblocks cleanly.
    let alive_file = std::fs::File::open(alive).expect("open alive FIFO");
    let pid = std::fs::read_to_string(ready)
        .expect("read descendant pid from ready FIFO")
        .trim()
        .parse::<i32>()
        .expect("parse descendant pid");
    (alive_file, pid)
}

#[cfg(target_os = "linux")]
fn assert_descendant_exited_sync(mut alive: std::fs::File, descendant_pid: i32, context: &str) {
    use std::io::Read as _;

    let (tx, rx) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = tx.send(alive.read_to_end(&mut buf));
    });
    let Ok(read) = rx.recv_timeout(Duration::from_secs(2)) else {
        let _ = nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(descendant_pid),
            nix::sys::signal::Signal::SIGKILL,
        );
        panic!("same-pgrp descendant survived {context}");
    };
    assert_eq!(read.expect("read descendant FIFO to EOF"), 0);
    reader.join().expect("join EOF reader");
}

#[cfg(target_os = "linux")]
async fn assert_descendant_exited_async(
    alive: std::fs::File,
    descendant_pid: i32,
    context: &'static str,
) {
    tokio::task::spawn_blocking(move || {
        assert_descendant_exited_sync(alive, descendant_pid, context);
    })
    .await
    .expect("join EOF assertion");
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn output_timeout_returns_promptly_when_setsid_grandchild_holds_stdout() {
    let dir = tempfile::tempdir().expect("tempdir");
    let pid_file = dir.path().join("grandchild.pid");
    let mut command = tokio::process::Command::new("sh");
    command.args([
        "-c",
        "setsid sh -c 'echo $$ > \"$1\"; exec sleep 30' _ \"$1\" & exec sleep 30",
        "_",
        pid_file.to_str().expect("utf8 path"),
    ]);

    let started = Instant::now();
    let result = output(
        &mut command,
        &CancellationToken::new(),
        Duration::from_millis(150),
    )
    .await;
    let elapsed = started.elapsed();
    cleanup_pid_file(&pid_file);

    assert_eq!(
        result.expect_err("expected timeout").kind(),
        io::ErrorKind::TimedOut
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "timed out command hung for {elapsed:?}"
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn output_cancel_returns_promptly_when_setsid_grandchild_holds_stdout() {
    let dir = tempfile::tempdir().expect("tempdir");
    let ready_fifo = dir.path().join("ready.fifo");
    make_fifo(&ready_fifo);
    let cancel = CancellationToken::new();
    let child_cancel = cancel.clone();
    let fifo_arg = ready_fifo.to_str().expect("utf8 path").to_owned();

    let task = tokio::spawn(async move {
        let mut command = tokio::process::Command::new("sh");
        command.args([
            "-c",
            "setsid sh -c 'printf \"%s\\n\" \"$$\" > \"$1\"; exec sleep 30' _ \"$1\" & exec sleep 30",
            "_",
            &fifo_arg,
        ]);
        output(&mut command, &child_cancel, Duration::from_secs(30)).await
    });

    let grandchild_pid: i32 = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::task::spawn_blocking(move || {
            std::fs::read_to_string(&ready_fifo)
                .expect("read ready FIFO")
                .trim()
                .parse::<i32>()
                .expect("parse grandchild pid")
        }),
    )
    .await
    .expect("grandchild should signal readiness")
    .expect("join ready reader");

    let started = Instant::now();
    cancel.cancel();
    let result = tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("cancelled output should return promptly")
        .expect("join task");
    let elapsed = started.elapsed();
    let _ = nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(grandchild_pid),
        nix::sys::signal::Signal::SIGKILL,
    );

    assert_eq!(
        result.expect_err("expected interruption").kind(),
        io::ErrorKind::Interrupted
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "cancelled command hung for {elapsed:?}"
    );
}

#[cfg(target_os = "linux")]
async fn run_early_exit_output_case(
    tag: &'static str,
    timeout: Duration,
    cancel_after_ready: bool,
    expected_kind: io::ErrorKind,
) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (ready_fifo, alive_fifo) = make_descendant_fifos(dir.path(), tag);
    let cancel = CancellationToken::new();
    let child_cancel = cancel.clone();
    let ready_arg = ready_fifo.to_str().expect("utf8 path").to_owned();
    let alive_arg = alive_fifo.to_str().expect("utf8 path").to_owned();

    let task = tokio::spawn(async move {
        let mut command = tokio::process::Command::new("sh");
        command.args([
            "-c",
            EARLY_EXIT_DESCENDANT_SCRIPT,
            "_",
            &ready_arg,
            &alive_arg,
        ]);
        output(&mut command, &child_cancel, timeout).await
    });

    let (alive, descendant_pid) = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::task::spawn_blocking(move || read_descendant_ready(&ready_fifo, &alive_fifo)),
    )
    .await
    .expect("descendant should become ready after direct child exits")
    .expect("join readiness task");

    if cancel_after_ready {
        cancel.cancel();
    }
    let result = tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("output must return promptly")
        .expect("join output task");
    assert_eq!(
        result.expect_err("expected termination error").kind(),
        expected_kind
    );
    assert_descendant_exited_async(alive, descendant_pid, tag).await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn output_cancel_and_timeout_kill_same_pgrp_descendant_after_direct_child_exits() {
    run_early_exit_output_case(
        "cancel",
        Duration::from_secs(30),
        true,
        io::ErrorKind::Interrupted,
    )
    .await;
    run_early_exit_output_case(
        "timeout",
        Duration::from_millis(500),
        false,
        io::ErrorKind::TimedOut,
    )
    .await;
}

#[cfg(target_os = "linux")]
#[test]
fn child_guard_drop_and_wait_kill_same_pgrp_descendant_after_direct_child_exits() {
    let dir = tempfile::tempdir().expect("tempdir");

    for (tag, wait_before_drop) in [("drop", false), ("wait", true)] {
        let (ready_fifo, alive_fifo) = make_descendant_fifos(dir.path(), tag);
        let mut command = std::process::Command::new("sh");
        command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .args([
                "-c",
                EARLY_EXIT_DESCENDANT_SCRIPT,
                "_",
                ready_fifo.to_str().expect("utf8 path"),
                alive_fifo.to_str().expect("utf8 path"),
            ]);
        let mut guard =
            ChildGuard::spawn_in_process_group(&mut command).expect("spawn in process group");
        let (alive, descendant_pid) = read_descendant_ready(&ready_fifo, &alive_fifo);
        if wait_before_drop {
            let status = guard
                .wait(&CancellationToken::new(), Duration::from_secs(5))
                .expect("wait observes direct child exit");
            assert!(status.success());
        } else {
            drop(guard);
        }
        assert_descendant_exited_sync(alive, descendant_pid, tag);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn output_caps_oversized_stdout_cleanly() {
    let mut command = tokio::process::Command::new("sh");
    command.args(["-c", "dd if=/dev/zero bs=65536 count=272 2>/dev/null"]);
    let out = output(
        &mut command,
        &CancellationToken::new(),
        Duration::from_secs(10),
    )
    .await
    .expect("oversized stdout should succeed cleanly");
    assert!(out.status.success());
    assert_eq!(out.stdout.len(), MAX_OUTPUT_BYTES as usize);
    assert!(out.stderr.is_empty());
}
