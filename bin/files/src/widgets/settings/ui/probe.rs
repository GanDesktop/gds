//! Shared lazy async probe for settings extension backends (tags, external thumbnailers).
//!
//! Probes remain dormant until [`AsyncProbe::activate`] is called when `Page::Extensions` mounts,
//! avoiding eager subprocess spawning (`balooctl`, `kioclient`, `bwrap`) whenever Settings opens.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::Rc;

use gds::{app::Gds, service::task_manager};
use tokio_util::sync::CancellationToken;
use zgui::prelude::*;
use zgui::reactive::{
    LocalStorage, Owner as UiOwner, ReadSignal, RenderEffect, RwSignal, on_cleanup_local,
    spawn_local,
};

use super::Preferences;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ProbeState<K, V> {
    Idle,
    Checking(K),
    Done { key: K, value: V },
}

pub(super) struct AsyncProbe<K: 'static, V: 'static> {
    state: RwSignal<ProbeState<K, V>, LocalStorage>,
    active: RwSignal<bool, LocalStorage>,
    refresh: RwSignal<u64, LocalStorage>,
    select: fn(&Preferences) -> K,
}

impl<K: 'static, V: 'static> Clone for AsyncProbe<K, V> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<K: 'static, V: 'static> Copy for AsyncProbe<K, V> {}

impl<K, V> AsyncProbe<K, V>
where
    K: Clone + PartialEq + 'static,
    V: Send + 'static,
{
    pub(super) fn new<F, Fut>(
        preferences: ReadSignal<Preferences, LocalStorage>,
        scope_name: &'static str,
        attempt_name: &'static str,
        select: fn(&Preferences) -> K,
        probe_fn: F,
        on_task_error: fn(task_manager::Error) -> V,
    ) -> Self
    where
        F: Fn(K, task_manager::Scope, CancellationToken) -> Fut + 'static,
        Fut: Future<Output = V> + Send + 'static,
    {
        let state = RwSignal::new_local(ProbeState::Idle);
        let active = RwSignal::new_local(false);
        let refresh = RwSignal::new_local(0_u64);

        let parent_scope = Gds::current().tasks().owner_scope(scope_name);
        let ui_owner = UiOwner::current();
        let in_flight: Rc<RefCell<Option<task_manager::Owner>>> = Rc::new(RefCell::new(None));
        let ui_task: Rc<RefCell<Option<zgui::reactive::Task>>> = Rc::new(RefCell::new(None));
        let generation: Rc<Cell<u64>> = Rc::new(Cell::new(0));
        let last_key: Rc<RefCell<Option<(u64, K)>>> = Rc::new(RefCell::new(None));

        let in_flight_cleanup = Rc::clone(&in_flight);
        let ui_task_cleanup = Rc::clone(&ui_task);
        on_cleanup_local(move || {
            if let Some(task) = ui_task_cleanup.borrow_mut().take() {
                task.cancel();
            }
            drop(in_flight_cleanup.borrow_mut().take());
        });

        let fx = RenderEffect::new(move |_| {
            if !active.get() {
                return;
            }
            let seq = refresh.get();
            let key = preferences.with(select);

            let unchanged = last_key
                .borrow()
                .as_ref()
                .is_some_and(|(prev_seq, prev_key)| *prev_seq == seq && *prev_key == key);
            if unchanged {
                return;
            }
            *last_key.borrow_mut() = Some((seq, key.clone()));

            let probe_gen = generation.get().wrapping_add(1);
            generation.set(probe_gen);

            if let Some(previous_task) = ui_task.borrow_mut().take() {
                previous_task.cancel();
            }

            // Replacing `in_flight` drops the prior `task_manager::Owner`, cancelling its token
            // and aborting any stale `spawn_cancellable_named` probe immediately.
            let attempt_owner = parent_scope.named_child(attempt_name);
            let attempt_scope = (*attempt_owner).clone();
            let attempt_cancel = attempt_owner.token();
            drop(in_flight.borrow_mut().replace(attempt_owner));

            state.set(ProbeState::Checking(key.clone()));

            let future = probe_fn(key.clone(), attempt_scope.clone(), attempt_cancel);
            let task = attempt_scope.spawn_cancellable_named(attempt_name, future);
            let generation_check = Rc::clone(&generation);
            let in_flight_done = Rc::clone(&in_flight);
            let ui_task_done = Rc::clone(&ui_task);
            let probe_key = key;

            let deliver = move || {
                spawn_local(async move {
                    let result = task.await;
                    if generation_check.get() != probe_gen {
                        return;
                    }
                    let Some(still_matches) =
                        preferences.try_with_untracked(|p| select(p) == probe_key)
                    else {
                        return;
                    };
                    if !still_matches {
                        return;
                    }
                    drop(in_flight_done.borrow_mut().take());
                    drop(ui_task_done.borrow_mut().take());

                    let value = match result {
                        Ok(value) => value,
                        Err(error) => on_task_error(error),
                    };
                    state.try_set(ProbeState::Done {
                        key: probe_key,
                        value,
                    });
                })
            };

            let spawned = if let Some(ref owner) = ui_owner {
                owner.with(deliver)
            } else {
                Gds::current().with(deliver)
            };
            if let Some(previous_task) = ui_task.borrow_mut().replace(spawned) {
                previous_task.cancel();
            }
        });
        on_cleanup_local(move || drop(fx));

        Self {
            state,
            active,
            refresh,
            select,
        }
    }

    #[cfg(test)]
    pub(super) fn seeded(select: fn(&Preferences) -> K, key: K, value: V) -> Self {
        Self {
            state: RwSignal::new_local(ProbeState::Done { key, value }),
            active: RwSignal::new_local(true),
            refresh: RwSignal::new_local(0_u64),
            select,
        }
    }

    pub(super) fn activate(&self) {
        if !self.active.get_untracked() {
            self.active.set(true);
        }
    }

    pub(super) fn trigger_refresh(&self) {
        self.active.set(true);
        self.refresh.update(|n| *n = n.wrapping_add(1));
    }

    pub(super) fn with_current<R>(
        &self,
        preferences: ReadSignal<Preferences, LocalStorage>,
        f: impl FnOnce(&ProbeState<K, V>, &K) -> R,
    ) -> R {
        let current = preferences.with(self.select);
        self.state.with(|state| f(state, &current))
    }

    pub(super) fn with_current_untracked<R>(
        &self,
        preferences: ReadSignal<Preferences, LocalStorage>,
        f: impl FnOnce(&ProbeState<K, V>, &K) -> R,
    ) -> R {
        let current = preferences.with_untracked(self.select);
        self.state.with_untracked(|state| f(state, &current))
    }

    pub(super) fn is_checking(&self, preferences: ReadSignal<Preferences, LocalStorage>) -> bool {
        self.with_current(preferences, |state, current| match state {
            ProbeState::Idle => self.active.get(),
            ProbeState::Checking(checked) => checked == current,
            ProbeState::Done { .. } => false,
        })
    }

    #[cfg(test)]
    pub(super) fn is_checking_untracked(
        &self,
        preferences: ReadSignal<Preferences, LocalStorage>,
    ) -> bool {
        self.with_current_untracked(preferences, |state, current| match state {
            ProbeState::Idle => self.active.get_untracked(),
            ProbeState::Checking(checked) => checked == current,
            ProbeState::Done { .. } => false,
        })
    }

    #[cfg(test)]
    pub(super) fn state_untracked(&self) -> ProbeState<K, V>
    where
        V: Clone,
    {
        self.state.get_untracked()
    }
}

#[cfg(test)]
#[derive(Default)]
pub(super) struct NotifyWaker {
    wakes: std::sync::Mutex<u64>,
    notify: std::sync::Condvar,
}

#[cfg(test)]
impl zgui::reactive::FrameWaker for NotifyWaker {
    fn wake(&self) {
        let mut wakes = self
            .wakes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *wakes += 1;
        self.notify.notify_all();
    }
}

#[cfg(test)]
impl NotifyWaker {
    pub(super) fn wait_until(
        &self,
        timeout: std::time::Duration,
        mut settled: impl FnMut() -> bool,
    ) {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            let seen = *self
                .wakes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let outcome = zgui::reactive::flush();
            if settled() {
                return;
            }
            if outcome.needs_another_frame {
                continue;
            }
            let mut wakes = self
                .wakes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            while *wakes == seen {
                let remaining = deadline
                    .checked_duration_since(std::time::Instant::now())
                    .expect("UI frame waker timed out waiting for async probe");
                let (guard, wait_result) = self
                    .notify
                    .wait_timeout(wakes, remaining)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                wakes = guard;
                assert!(
                    !wait_result.timed_out() || *wakes != seen,
                    "UI frame waker timed out waiting for async probe"
                );
            }
        }
    }
}
