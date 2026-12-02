use std::{
    cell::RefCell,
    net::{Ipv4Addr, SocketAddr},
    rc::Rc,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use gds::app::Gds;
use gds::service::remote::{Address, Protocol};
use gds::service::task_manager::Supervisor;
use zgui::prelude::*;
use zgui::reactive::{FrameWaker, Mounted, RwSignal, TestWaker, flush, install, set_frame_waker};

use super::{Connector, DepartingView, DialogState};
use crate::features::connect_server::model::Intent;

#[test]
fn cancelling_or_switching_protocol_disposes_secrets_without_disposing_window() {
    let _ = install();
    set_frame_waker(Arc::new(TestWaker::default()));
    let supervisor = Supervisor::new(false).expect("start test supervisor");
    let scope = supervisor.scope();
    let address = Address::parse("sftp://alice@example.com:22/srv").expect("valid sftp address");

    let root = Mounted::new();
    root.with(|| {
        let _app = Gds::install(scope.clone());
        let window_signal = RwSignal::new_local(7u32);
        let connector = Connector::new(scope.clone());

        // 1. Open form with SFTP address, populate password and passphrase, then cancel.
        connector.prompt(Some(address.clone()), Intent::Add, |_| {});
        let DialogState::Form { form, .. } = connector.0.dialog.get_untracked() else {
            panic!("expected open Form state");
        };
        let (pw_sig, pass_sig) = form
            .secret_signals_for_test()
            .expect("SFTP form exposes password and passphrase signals");
        let pw_sig = pw_sig.expect("password signal");
        let pass_sig = pass_sig.expect("passphrase signal");
        let _ = pw_sig.try_set("top-secret-password".to_owned());
        let _ = pass_sig.try_set("top-secret-passphrase".to_owned());
        assert_eq!(
            pw_sig.try_get_untracked().as_deref(),
            Some("top-secret-password")
        );

        connector.cancel();
        assert!(
            pw_sig.try_get_untracked().is_none(),
            "cancelling Connect Server must immediately dispose the password signal"
        );
        assert!(
            pass_sig.try_get_untracked().is_none(),
            "cancelling Connect Server must immediately dispose the passphrase signal"
        );
        assert_eq!(
            connector.0.departing_view(),
            Some(DepartingView::Form {
                intent: Intent::Add,
                protocol: Some(Protocol::Sftp),
                error: None,
            }),
            "departing snapshot must be secret-free"
        );
        assert_eq!(
            window_signal.try_get_untracked(),
            Some(7),
            "disposing form child Owner must not dispose parent window signals"
        );

        // 2. Switching back to protocol selection disposes Fields secrets while Form stays open.
        connector.prompt(Some(address), Intent::Add, |_| {});
        let DialogState::Form { form: form2, .. } = connector.0.dialog.get_untracked() else {
            panic!("expected second Form state");
        };
        let (pw2, pass2) = form2
            .secret_signals_for_test()
            .expect("second form secret signals");
        let pw2 = pw2.expect("password signal 2");
        let pass2 = pass2.expect("passphrase signal 2");
        let _ = pw2.try_set("draft-secret".to_owned());
        let _ = pass2.try_set("draft-passphrase".to_owned());

        form2.clear_fields();
        assert!(
            pw2.try_get_untracked().is_none(),
            "leaving protocol fields must dispose password signal immediately"
        );
        assert!(
            pass2.try_get_untracked().is_none(),
            "leaving protocol fields must dispose passphrase signal immediately"
        );

        // Cancelling an in-flight submission also disposes the draft.
        form2.select_protocol(Protocol::Sftp);
        form2.populate_password_for_test("127.0.0.1", "alice", "submit-secret");
        let (pw3, _) = form2
            .secret_signals_for_test()
            .expect("third form secret signals");
        let pw3 = pw3.expect("password signal 3");
        assert_eq!(pw3.try_get_untracked().as_deref(), Some("submit-secret"));

        connector.submit();
        assert!(connector.is_connecting_untracked());
        connector.cancel();
        assert!(pw3.try_get_untracked().is_none());
        assert_eq!(window_signal.try_get_untracked(), Some(7));
    });

    root.unmount();
    supervisor.shutdown();
}

struct FrameReady(mpsc::SyncSender<()>);

impl FrameWaker for FrameReady {
    fn wake(&self) {
        let _ = self.0.try_send(());
    }
}

fn wait_for_error(connector: &Connector, frames: &mpsc::Receiver<()>) -> super::form::Form {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let frame = flush();
        match connector.0.dialog.get_untracked() {
            DialogState::Form {
                form,
                error: Some(message),
                ..
            } => {
                assert!(!message.is_empty());
                return form;
            }
            DialogState::Connecting { .. } => {}
            _ => panic!("expected the failed connection to return to the form with an error"),
        }
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .expect("connection timed out");
        if !frame.needs_another_frame {
            frames
                .recv_timeout(remaining)
                .expect("connection completion did not wake the UI");
        }
    }
}

fn check_failed_submission(scheme: &str, intent: Intent) {
    // Reserve a local port without listening so every real connection is refused.
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket
        .bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
        .unwrap();
    let endpoint = socket.local_addr().unwrap();
    let address = Address::parse(&format!("{scheme}://alice@{endpoint}/shared/folder")).unwrap();
    let _ = install();
    let (notify, frames) = mpsc::sync_channel(1);
    set_frame_waker(Arc::new(FrameReady(notify)));
    let supervisor = Supervisor::new(false).unwrap();
    let root = Mounted::new();
    root.with(|| {
        let _app = Gds::install(supervisor.scope());
        let connector = Connector::new(supervisor.scope());
        let completion = Rc::new(RefCell::new(Vec::new()));
        let results = completion.clone();
        connector.open_form(
            Some(address.clone()),
            Some(true),
            true,
            Some(super::InitialAuth::Password),
            super::Attempt {
                intent,
                completed: Rc::new(move |result| results.borrow_mut().push(result)),
            },
            None,
        );
        let DialogState::Form { form, .. } = connector.0.dialog.get_untracked() else {
            panic!("expected connection form");
        };
        form.populate_password_for_test("127.0.0.1", "alice", "first-try");
        connector.submit();
        let retry = wait_for_error(&connector, &frames);
        let request = retry.request().unwrap();
        assert_eq!(request.address, address);
        assert_eq!(request.credentials.password, "first-try");
        assert!(request.remember);

        let (password, _) = retry.secret_signals_for_test().unwrap();
        let password = password.unwrap();
        password.set("second-try".into());
        connector.submit();
        let retry = wait_for_error(&connector, &frames);
        assert_eq!(retry.request().unwrap().credentials.password, "second-try");
        assert!(completion.borrow().is_empty());
        connector.cancel();
        assert_eq!(*completion.borrow(), [Err(String::new())]);
        assert!(password.try_get_untracked().is_none());
    });
    root.unmount();
    supervisor.shutdown();
}

#[test]
fn failed_smb_add_keeps_the_form_for_retry() {
    check_failed_submission("smb", Intent::Add);
}

#[test]
fn failed_sftp_open_keeps_the_form_for_retry() {
    check_failed_submission("sftp", Intent::Open);
}

#[test]
fn stale_overlay_cleanup_does_not_clobber_newly_opened_dialog_departing_snapshot() {
    let _ = install();
    set_frame_waker(Arc::new(TestWaker::default()));
    let supervisor = Supervisor::new(false).expect("start test supervisor");
    let scope = supervisor.scope();
    let sftp = Address::parse("sftp://alice@example.com:22/srv").expect("valid sftp address");
    let smb = Address::parse("smb://bob@nas.local/share").expect("valid smb address");

    let root = Mounted::new();
    root.with(|| {
        let _app = Gds::install(scope.clone());
        let connector = Connector::new(scope.clone());

        // First dialog opens and records mount generation 1, then closes into exit animation.
        connector.prompt(Some(sftp), Intent::Add, |_| {});
        let first_generation = connector.0.departing_generation();
        connector.cancel();
        assert_eq!(
            connector.0.departing_view(),
            Some(DepartingView::Form {
                intent: Intent::Add,
                protocol: Some(Protocol::Sftp),
                error: None,
            })
        );

        // Second dialog opens before the outgoing overlay's exit animation unmounts.
        connector.prompt(Some(smb), Intent::Add, |_| {});
        let second_generation = connector.0.departing_generation();
        assert_ne!(first_generation, second_generation);

        // Outgoing overlay cleanup fires with the stale generation and must not clear the new snapshot.
        connector.0.clear_departing_if_matching(first_generation);
        assert_eq!(
            connector.0.departing_view(),
            Some(DepartingView::Form {
                intent: Intent::Add,
                protocol: Some(Protocol::Smb),
                error: None,
            })
        );

        // Matching cleanup after the second dialog closes clears the slot cleanly.
        connector.cancel();
        connector.0.clear_departing_if_matching(second_generation);
        assert_eq!(connector.0.departing_view(), None);
    });

    root.unmount();
    supervisor.shutdown();
}
