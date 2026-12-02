use super::Gds;
use crate::service::task_manager::Supervisor;
use std::{sync::Arc, time::Duration};
use zgui::reactive::{
    Mounted, RwSignal, TestWaker, background, blocking, flush, install, prelude::*,
    set_frame_waker, spawn_local,
};

fn pump(waker: &TestWaker, settled: impl Fn() -> bool) {
    for _ in 0..2_000 {
        flush();
        if settled() {
            return;
        }
        std::thread::sleep(Duration::from_millis(1));
        let _ = waker.take();
    }
    panic!("reactive background tasks did not complete within budget");
}

#[test]
fn background_and_blocking_survive_ephemeral_supervisor_shutdown() {
    install().expect("install reactive runtime");
    let waker = Arc::new(TestWaker::default());
    set_frame_waker(waker.clone());

    let first_supervisor = Supervisor::new(false).expect("start first I/O supervisor");
    let first_root = Mounted::new();
    let primed = first_root.with(|| {
        let _gds = Gds::install(first_supervisor.scope());
        let primed = RwSignal::new(false);
        let _task = spawn_local(async move {
            assert_eq!(blocking(|| 1_u32).await, 1);
            primed.set(true);
        });
        primed
    });
    pump(&waker, || primed.get_untracked());
    first_root.unmount();
    first_supervisor.shutdown();

    let second_supervisor = Supervisor::new(false).expect("start second I/O supervisor");
    let second_root = Mounted::new();
    let outcome = second_root.with(|| {
        let _gds = Gds::install(second_supervisor.scope());
        let outcome = RwSignal::new(None);
        let _task = spawn_local(async move {
            let blocked = blocking(|| 42).await;
            let async_bg = background(async {
                tokio::time::sleep(Duration::from_millis(1)).await;
                7
            })
            .await;
            tokio::time::sleep(Duration::from_millis(1)).await;
            outcome.set(Some((blocked, async_bg)));
        });
        outcome
    });
    pump(&waker, || outcome.get_untracked().is_some());
    assert_eq!(outcome.get_untracked(), Some((42, 7)));

    second_root.unmount();
    second_supervisor.shutdown();
}

#[test]
fn application_root_releases_services_after_its_last_client_drops() {
    use std::rc::Rc;
    install().expect("install reactive runtime");
    let root = Mounted::new();
    let owner = root.owner().clone();
    let service = root.with(|| Gds::install(Default::default()));
    let weak = Rc::downgrade(&service.services);
    assert!(
        root.with(zgui::reactive::use_local_context::<super::RootContext>)
            .is_some()
    );
    let usage = root.with(Gds::try_current).unwrap();
    assert!(std::ptr::eq(usage.services(), service.services()));
    drop(usage);
    drop(service);
    assert!(root.with(Gds::try_current).is_some());
    root.unmount();
    assert!(owner.with(Gds::try_current).is_none());
    assert!(weak.upgrade().is_none());

    let next = Mounted::new();
    next.with(|| {
        Gds::install(Default::default());
    });
    assert!(owner.with(Gds::try_current).is_none());
    assert!(next.with(Gds::try_current).is_some());
    next.unmount();
}

#[test]
fn application_service_lives_with_owner_and_drops_on_unmount() {
    use super::ApplicationService;
    use std::rc::Rc;

    install().expect("install reactive runtime");
    let root = Mounted::new();
    let owner = root.owner().clone();
    let weak = root.with(|| {
        let value = Rc::new(42_u32);
        let weak = Rc::downgrade(&value);
        ApplicationService::install(value);
        weak
    });

    let child = root.with(Mounted::new);
    assert_eq!(
        child.with(ApplicationService::<Rc<u32>>::get).as_deref(),
        Some(&42)
    );
    child.unmount();
    assert_eq!(
        root.with(ApplicationService::<Rc<u32>>::get).as_deref(),
        Some(&42)
    );

    root.unmount();
    assert!(owner.with(ApplicationService::<Rc<u32>>::get).is_none());
    assert!(weak.upgrade().is_none());
}
