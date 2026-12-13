use super::*;
use std::task::{Context, Poll, Waker};

mod inspection;

#[test]
fn root_waits_for_descendants_and_rejects_late_work() {
    let root = Scope::default();
    let child = root.child();
    let grandchild = child.child();
    let running = grandchild.register().unwrap();
    let mut shutdown = Box::pin(root.shutdown());
    let mut cx = Context::from_waker(Waker::noop());
    assert_eq!(shutdown.as_mut().poll(&mut cx), Poll::Pending);
    assert!(grandchild.token().is_cancelled());
    assert!(grandchild.register().is_err());
    assert!(root.child().register().is_err());
    drop(running);
    assert_eq!(shutdown.as_mut().poll(&mut cx), Poll::Ready(()));
}

#[test]
fn dropping_owner_cancels_only_its_subtree() {
    let root = Scope::default();
    let first = root.child();
    let second = root.child();
    let descendant = first.child();
    drop(first);
    assert!(descendant.token().is_cancelled());
    assert!(!second.token().is_cancelled());
    assert!(second.register().is_ok());
}

#[tokio::test]
async fn cancellation_does_not_abort_cleanup_and_detached_tasks_are_waited() {
    let root = Scope::with_handle(tokio::runtime::Handle::current(), false);
    let owner = root.child();
    let cancel = owner.token();
    let (release, ready) = tokio::sync::oneshot::channel();
    let (finished, done) = tokio::sync::oneshot::channel();
    let handle = owner.spawn(async move {
        cancel.cancelled().await;
        ready.await.unwrap();
        finished.send(()).unwrap();
    });
    drop(handle);
    root.cancel();
    let mut shutdown = Box::pin(root.shutdown());
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(10), &mut shutdown)
            .await
            .is_err()
    );
    release.send(()).unwrap();
    shutdown.await;
    done.await.unwrap();
}

#[tokio::test]
async fn threads_and_blocking_jobs_share_the_root_barrier() {
    let root = Scope::with_handle(tokio::runtime::Handle::current(), false);
    let (send, receive) = std::sync::mpsc::channel();
    let thread = root
        .spawn_thread(std::thread::Builder::new(), move || {
            receive.recv().unwrap();
        })
        .unwrap();
    let (release, ready) = std::sync::mpsc::channel();
    let work = root.spawn_blocking(move || ready.recv().unwrap());
    root.cancel();
    send.send(()).unwrap();
    thread.join().unwrap();
    let mut shutdown = Box::pin(root.shutdown());
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(10), &mut shutdown)
            .await
            .is_err()
    );
    release.send(()).unwrap();
    shutdown.await;
    work.await.unwrap();
}

#[cfg(unix)]
#[test]
fn cancelled_child_is_killed_and_reaped_before_completion() {
    let child = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .expect("sleep process");
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
    let pid = child.id();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let mut guard = process::ChildGuard::new(child);
    assert_eq!(
        guard
            .wait(&cancel, std::time::Duration::from_secs(1))
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::Interrupted
    );
    drop(guard);
    #[cfg(target_os = "linux")]
    assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
}

#[cfg(unix)]
#[tokio::test]
async fn async_process_captures_output_and_reaps_cancelled_child() {
    let mut command = tokio::process::Command::new("sh");
    command.args(["-c", "printf out; printf err >&2"]);
    let output = process::output(
        &mut command,
        &CancellationToken::new(),
        std::time::Duration::from_secs(5),
    )
    .await
    .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"out");
    assert_eq!(output.stderr, b"err");

    let directory = tempfile::tempdir().expect("tempdir");
    let fifo_path = directory.path().join("pid.fifo");
    nix::unistd::mkfifo(&fifo_path, nix::sys::stat::Mode::S_IRWXU).expect("create pid fifo");
    let root = Scope::with_handle(tokio::runtime::Handle::current(), false);
    let cancel = root.token();
    let mut command = tokio::process::Command::new("sh");
    command
        .current_dir(directory.path())
        .args(["-c", "printf '%s\\n' \"$$\" > pid.fifo; exec sleep 30"]);
    let task = root.spawn(async move {
        process::output(&mut command, &cancel, std::time::Duration::from_secs(5)).await
    });
    let read_fifo = fifo_path.clone();
    let pid_reader = tokio::task::spawn_blocking(move || std::fs::read_to_string(&read_fifo));
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
    let pid: u32 = match tokio::time::timeout(std::time::Duration::from_secs(5), pid_reader).await {
        Ok(Ok(Ok(text))) => text.trim().parse().expect("numeric child pid"),
        other => {
            use std::os::unix::fs::OpenOptionsExt;
            let _ = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(nix::libc::O_NONBLOCK)
                .open(&fifo_path);
            root.shutdown().await;
            panic!("failed to read child pid from fifo: {other:?}");
        }
    };
    root.shutdown().await;
    assert_eq!(
        task.await
            .expect("join output task")
            .expect_err("cancelled child must be interrupted")
            .kind(),
        std::io::ErrorKind::Interrupted
    );
    #[cfg(target_os = "linux")]
    assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
}

#[test]
fn bound_executor_runs_without_an_ambient_runtime_and_rejects_late_work() {
    let supervisor = Supervisor::new(false).expect("executor");
    let root = supervisor.scope();
    let task = root.spawn(async { 42 });
    assert_eq!(supervisor.block_on(task).unwrap().unwrap(), 42);
    root.cancel();
    let task = root.spawn(async { panic!("closed scope must never poll new work") });
    let mut task = Box::pin(task);
    assert!(matches!(
        task.as_mut().poll(&mut Context::from_waker(Waker::noop())),
        Poll::Ready(Err(Error::Closed(_)))
    ));
    let blocking = root.spawn_blocking(|| panic!("closed scope must never execute new work"));
    let mut blocking = Box::pin(blocking);
    assert!(matches!(
        blocking
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop())),
        Poll::Ready(Err(Error::Closed(_)))
    ));
}

#[tokio::test]
async fn retained_disposable_task_does_not_prevent_shutdown() {
    let root = Scope::with_handle(tokio::runtime::Handle::current(), false);
    let task = root.spawn_cancellable(std::future::pending::<()>());
    root.shutdown().await;
    assert!(matches!(task.await, Err(Error::Closed(_))));
}

#[tokio::test]
async fn task_preserves_no_executor_error() {
    let unbound = Scope::default();
    assert!(matches!(
        unbound.spawn(async { 1 }).await,
        Err(Error::NoExecutor)
    ));
}
