use std::sync::Arc;

use gds::app::Gds;
use gds::service::remote::{Address, Protocol};
use gds::service::task_manager::Supervisor;
use zgui::prelude::*;
use zgui::reactive::{Mounted, RwSignal, TestWaker, install, set_frame_waker};

use super::{Connector, DepartingView, DialogState};
use crate::features::connect_server::model::Intent;

#[test]
fn cancel_protocol_switch_and_submit_dispose_secret_signals_without_disposing_window() {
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

        // 3. Selecting a protocol, entering a password, and submitting disposes the form signals
        //    immediately upon transitioning to Connecting.
        form2.select_protocol(Protocol::Sftp);
        form2.populate_sftp_credentials_for_test("example.com", "alice", "submit-secret");
        let (pw3, _) = form2
            .secret_signals_for_test()
            .expect("third form secret signals");
        let pw3 = pw3.expect("password signal 3");
        assert_eq!(pw3.try_get_untracked().as_deref(), Some("submit-secret"));

        connector.submit();
        assert!(
            pw3.try_get_untracked().is_none(),
            "submitting Connect Server must immediately scrub and dispose form secret signals"
        );
        connector.cancel();
        assert_eq!(window_signal.try_get_untracked(), Some(7));
    });

    root.unmount();
    supervisor.shutdown();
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
