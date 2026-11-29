//! Removable volume mount, unmount, eject, power-off, rename, and drain-queue workflows.

use std::{cell::RefCell, collections::HashSet, ffi::OsString, rc::Rc};

use gds::app::Gds;
use gds::i18n as gds_i18n;
use gds::service::remote::keyring;
use gds::ui::IconName;
use zgui::prelude::*;
use zgui::reactive::{RenderEffect, on_cleanup_local, spawn_local};

use super::super::{
    navigation::Navigator,
    projection::Rows,
    state::{context::Context, model::ConfirmOptions},
};
use crate::{
    entities::location::{
        Location,
        volumes::{self, DeviceAction},
    },
    shared::i18n,
};

fn device_action_label(action: &DeviceAction) -> &'static str {
    match action {
        DeviceAction::Mount(_) => "device-mount",
        DeviceAction::SetLabel { .. } => "volume-rename",
        DeviceAction::Unlock { .. } => "device-unlock",
        DeviceAction::Lock(_) => "device-lock",
        DeviceAction::Unmount(_) => "device-unmount",
        DeviceAction::PowerOff(_) => "device-power-off",
        DeviceAction::Eject(_) => "device-eject",
    }
}

fn device_action_success_label(action: &DeviceAction) -> &'static str {
    match action {
        DeviceAction::Mount(_) => "device-mounted",
        DeviceAction::SetLabel { .. } => "volume-renamed",
        DeviceAction::Unlock { .. } => "device-unlocked",
        DeviceAction::Lock(_) => "device-locked-success",
        DeviceAction::Unmount(_) => "device-unmounted",
        DeviceAction::PowerOff(_) => "device-powered-off",
        DeviceAction::Eject(_) => "device-ejected",
    }
}

thread_local! {
    static DEVICE_DRAIN_WINDOWS: RefCell<HashSet<usize>> = RefCell::new(HashSet::new());
    static UNLOCK_LOOKUP_IN_FLIGHT: RefCell<HashSet<volumes::VolumeId>> = RefCell::new(HashSet::new());
}

struct UnlockLookupGuard {
    volume_id: volumes::VolumeId,
}

impl UnlockLookupGuard {
    fn try_acquire(volume_id: volumes::VolumeId) -> Option<Self> {
        let inserted =
            UNLOCK_LOOKUP_IN_FLIGHT.with(|slot| slot.borrow_mut().insert(volume_id.clone()));
        inserted.then_some(Self { volume_id })
    }
}

impl Drop for UnlockLookupGuard {
    fn drop(&mut self) {
        UNLOCK_LOOKUP_IN_FLIGHT.with(|slot| {
            slot.borrow_mut().remove(&self.volume_id);
        });
    }
}

fn ensure_device_drain_observer(ctx: &Context) {
    let window_key = Rc::as_ptr(&ctx.0) as usize;
    let first_time = DEVICE_DRAIN_WINDOWS.with(|slot| slot.borrow_mut().insert(window_key));
    if !first_time {
        return;
    }
    let weak = ctx.downgrade();
    ctx.0.owner.with(|| {
        let fx = RenderEffect::new(move |_| {
            let Some(ctx) = weak.upgrade() else {
                return;
            };
            let _ = ctx.background_tasks_revision().get();
            let _ = ctx.0.revision.get();
            let has_pending = ctx.read_untracked(|state| !state.pending_device_removals.is_empty());
            if has_pending {
                let drain_weak = ctx.downgrade();
                drop(spawn_local(async move {
                    if let Some(ctx) = drain_weak.upgrade() {
                        DeviceOps(&ctx).drain_device_removals();
                    }
                }));
            }
        });
        on_cleanup_local(move || {
            drop(fx);
            DEVICE_DRAIN_WINDOWS.with(|slot| {
                slot.borrow_mut().remove(&window_key);
            });
        });
    });
}

pub(super) fn pending_removals_include(
    snapshot: &volumes::Snapshot,
    pending: &[DeviceAction],
    id: &volumes::VolumeId,
) -> bool {
    pending.iter().any(|action| {
        if action.volume() == id {
            return true;
        }
        let scope = DeviceAction::PowerOff(action.volume().clone());
        snapshot
            .removal_volumes(&scope)
            .iter()
            .any(|volume| &volume.id == id)
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UnlockSource {
    Keyring,
    Prompt { remember: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::pages::workspace) enum PostUnlock {
    #[allow(dead_code)]
    Stay,
    OpenCurrentTab,
    OpenNewTab,
}

impl PostUnlock {
    fn mount_after(self) -> bool {
        matches!(self, Self::OpenCurrentTab | Self::OpenNewTab)
    }

    fn open_new_tab(self) -> Option<bool> {
        match self {
            Self::Stay => None,
            Self::OpenCurrentTab => Some(false),
            Self::OpenNewTab => Some(true),
        }
    }
}

pub(in crate::pages::workspace) struct DeviceOps<'a>(pub &'a Context);

impl DeviceOps<'_> {
    pub(in crate::pages::workspace) fn device_is_busy(&self, id: &volumes::VolumeId) -> bool {
        let service_busy = self.0.0.volumes.is_busy(id);
        let snapshot = self.0.0.volumes.snapshot();
        service_busy
            || self.0.read(|state| {
                pending_removals_include(&snapshot, &state.pending_device_removals, id)
            })
    }

    pub(in crate::pages::workspace) fn device_is_busy_untracked(
        &self,
        id: &volumes::VolumeId,
    ) -> bool {
        let service_busy = self.0.0.volumes.is_busy_untracked(id);
        let snapshot = self.0.0.volumes.snapshot_untracked();
        service_busy
            || self.0.read_untracked(|state| {
                pending_removals_include(&snapshot, &state.pending_device_removals, id)
            })
    }

    fn device_has_tasks_untracked(&self, action: &DeviceAction) -> bool {
        action.removes()
            && (self.0.has_background_tasks_untracked()
                || self.0.read_untracked(|state| state.operation.busy()))
    }

    pub(in crate::pages::workspace) fn request_device_action(&self, action: DeviceAction) {
        if !action.removes() {
            self.start_device_operation(action);
            return;
        }
        if self.device_is_busy_untracked(action.volume()) {
            return;
        }
        let count = self
            .0
            .0
            .volumes
            .snapshot_untracked()
            .removal_volumes(&action)
            .len();
        let waiting = self.device_has_tasks_untracked(&action);
        if !waiting
            && (matches!(action, DeviceAction::Unmount(_) | DeviceAction::Lock(_)) || count <= 1)
        {
            self.start_device_operation(action);
            return;
        }

        let title = i18n::text_untracked(device_action_label(&action));
        let message = if waiting {
            i18n::text_untracked("device-removal-wait-message")
        } else {
            gds_i18n::count_untracked("device-removal-scope", count)
        };
        let primary = i18n::text_untracked(if waiting {
            "device-removal-wait"
        } else {
            device_action_label(&action)
        });
        let options = ConfirmOptions {
            icon: Some(IconName::HardDrive),
            primary_icon: Some(IconName::Check),
            destructive: false,
            items: Vec::new(),
            overflow_count: 0,
        };
        let ctx = self.0.clone();
        self.0
            .confirm_with_options(title, message, primary, options, move || {
                let devices = DeviceOps(&ctx);
                if devices.device_has_tasks_untracked(&action) {
                    ensure_device_drain_observer(&ctx);
                    ctx.update(|state| {
                        if !state.pending_device_removals.contains(&action) {
                            state.pending_device_removals.push(action.clone());
                        }
                    });
                } else {
                    devices.start_device_operation(action.clone());
                }
            });
    }

    fn drain_device_removals(&self) {
        let queued = self
            .0
            .read_untracked(|state| state.pending_device_removals.clone());
        if queued.is_empty() {
            return;
        }
        let mut still_waiting = Vec::new();
        let mut ready = Vec::new();
        for action in queued {
            if self.device_has_tasks_untracked(&action) {
                still_waiting.push(action);
            } else {
                ready.push(action);
            }
        }
        self.0.update(|state| {
            state.pending_device_removals = still_waiting;
        });
        for action in ready {
            self.start_device_operation(action);
        }
    }

    fn start_device_operation(&self, action: DeviceAction) {
        let success_key = device_action_success_label(&action);
        let mounted_volume =
            matches!(action, DeviceAction::Mount(_)).then(|| action.volume().clone());
        let report_rx = match self.0.0.volumes.operate(action) {
            Ok(rx) => rx,
            Err(error) => {
                self.report_device_error(error);
                return;
            }
        };
        let weak = self.0.downgrade();
        self.0.0.owner.with(|| {
            drop(spawn_local(async move {
                let Ok(report) = report_rx.await else {
                    return;
                };
                let Some(ctx) = weak.upgrade() else {
                    return;
                };
                let devices = DeviceOps(&ctx);
                match report.outcome {
                    volumes::OperationOutcome::Completed(_) => {
                        if let Some(id) = &mounted_volume {
                            devices.refresh_mounted_volume_tabs(id);
                        }
                        if let Some(refresh_error) = report.refresh_error {
                            ctx.report_notice(format!(
                                "{}: {refresh_error}",
                                i18n::text_untracked(success_key)
                            ));
                        } else {
                            ctx.report_success(i18n::text_untracked(success_key));
                        }
                    }
                    volumes::OperationOutcome::Partial { progress, error } => {
                        devices.report_partial_outcome(&progress, &error);
                    }
                    volumes::OperationOutcome::Failed(error) => {
                        devices.report_device_error(error);
                    }
                }
                Navigator(&ctx).refresh();
            }));
        });
    }

    fn refresh_mounted_volume_tabs(&self, id: &volumes::VolumeId) {
        let rows = Rows(self.0);
        let ids: Vec<u64> = self.0.read_untracked(|state| {
            state
                .tabs
                .iter()
                .filter(|tab| match tab.navigation.location() {
                    Location::Volume { identity, .. } => rows
                        .volume_at_location_untracked(identity)
                        .is_some_and(|vol| &vol.id == id),
                    _ => false,
                })
                .map(|tab| tab.id)
                .collect()
        });
        let navigator = Navigator(self.0);
        for tab_id in ids {
            navigator.refresh_tab(tab_id);
        }
    }

    fn report_device_error(&self, error: volumes::Error) {
        let headline = i18n::text_untracked("device-operation-failed");
        self.0.report_notice(format!("{headline}: {error}"));
    }

    fn report_partial_outcome(
        &self,
        progress: &volumes::CommittedProgress,
        error: &volumes::Error,
    ) {
        let headline = i18n::text_untracked("device-operation-incomplete");
        let summary = progress.summary();
        if summary.is_empty() {
            self.0.report_notice(format!("{headline}: {error}"));
        } else {
            self.0
                .report_notice(format!("{headline} ({summary}): {error}"));
        }
    }

    pub(in crate::pages::workspace) fn rename_volume(&self, volume: volumes::Volume) {
        let ctx = self.0.clone();
        let volume_id = volume.id.clone();
        self.0.prompt_name(
            i18n::text_untracked("volume-rename"),
            volume.label,
            move |new_label| {
                DeviceOps(&ctx).request_device_action(DeviceAction::SetLabel {
                    volume: volume_id.clone(),
                    label: new_label,
                });
            },
        );
    }

    pub(in crate::pages::workspace) fn open_volume(&self, id: &volumes::VolumeId, new_tab: bool) {
        let Some(volume) = self.0.0.volumes.snapshot_untracked().volume(id).cloned() else {
            self.0
                .report_notice(i18n::text_untracked("device-reconnect-missing"));
            return;
        };
        if !volume.mount_points.is_empty() {
            let location = Location::Volume {
                identity: Rows::volume_identity(&volume),
                relative: OsString::new(),
            };
            let navigator = Navigator(self.0);
            if new_tab {
                navigator.new_tab(Some(location));
            } else {
                navigator.open(location);
            }
            return;
        }
        if volume.locked {
            let post_unlock = if new_tab {
                PostUnlock::OpenNewTab
            } else {
                PostUnlock::OpenCurrentTab
            };
            self.unlock_volume(volume, post_unlock);
            return;
        }
        if !volume.mountable {
            self.0
                .report_notice(i18n::text_untracked("device-not-mounted"));
            return;
        }
        let Ok(report_rx) = self
            .0
            .0
            .volumes
            .operate(DeviceAction::Mount(volume.id.clone()))
        else {
            self.0
                .report_notice(i18n::text_untracked("device-path-unavailable"));
            return;
        };
        let identity = Rows::volume_identity(&volume);
        let weak = self.0.downgrade();
        self.0.0.owner.with(|| {
            drop(spawn_local(async move {
                let Ok(report) = report_rx.await else {
                    return;
                };
                let Some(ctx) = weak.upgrade() else {
                    return;
                };
                let devices = DeviceOps(&ctx);
                match report.outcome {
                    volumes::OperationOutcome::Completed(_) => {
                        let location = Location::Volume {
                            identity,
                            relative: OsString::new(),
                        };
                        let navigator = Navigator(&ctx);
                        if new_tab {
                            navigator.new_tab(Some(location));
                        } else {
                            navigator.open(location);
                        }
                        if let Some(refresh_error) = report.refresh_error {
                            ctx.report_notice(format!(
                                "{}: {refresh_error}",
                                i18n::text_untracked("device-mounted")
                            ));
                        }
                    }
                    volumes::OperationOutcome::Partial { progress, error } => {
                        devices.report_partial_outcome(&progress, &error);
                    }
                    volumes::OperationOutcome::Failed(error) => {
                        ctx.report_notice(error.to_string());
                    }
                }
            }));
        });
    }

    pub(in crate::pages::workspace) fn reconnect_volume(&self) {
        let location = self
            .0
            .read_untracked(|state| state.tab().navigation.location().clone());
        let Location::Volume { ref identity, .. } = location else {
            Navigator(self.0).refresh();
            return;
        };
        self.0.0.volumes.refresh();
        if let Some(volume) = Rows(self.0).volume_at_location_untracked(identity) {
            if !volume.mount_points.is_empty() {
                Navigator(self.0).refresh();
            } else {
                self.open_volume(&volume.id, false);
            }
        } else {
            self.0
                .report_notice(i18n::text_untracked("device-reconnect-missing"));
        }
    }

    pub(in crate::pages::workspace) fn unlock_volume(
        &self,
        volume: volumes::Volume,
        post_unlock: PostUnlock,
    ) {
        if !volume.locked || self.device_is_busy_untracked(&volume.id) {
            return;
        }
        let Some(crypto_uuid) = volume.crypto_uuid.clone() else {
            self.show_unlock_prompt(volume, post_unlock, None);
            return;
        };
        let Some(lookup_guard) = UnlockLookupGuard::try_acquire(volume.id.clone()) else {
            return;
        };
        let task = self.0.scope().spawn_cancellable_named(
            "Lookup encrypted volume passphrase",
            async move {
                match keyring::has_saved_volume_passphrase(&crypto_uuid).await {
                    Ok(true) => keyring::lookup_volume_passphrase(&crypto_uuid)
                        .await
                        .ok()
                        .flatten(),
                    _ => None,
                }
            },
        );
        let weak = self.0.downgrade();
        self.0.0.owner.with(|| {
            drop(spawn_local(async move {
                let result = task.await;
                drop(lookup_guard);
                let Some(ctx) = weak.upgrade() else {
                    return;
                };
                let current = ctx
                    .0
                    .volumes
                    .snapshot_untracked()
                    .volume(&volume.id)
                    .cloned()
                    .unwrap_or(volume);
                if !current.locked {
                    if let Some(new_tab) = post_unlock.open_new_tab() {
                        DeviceOps(&ctx).open_volume(&current.id, new_tab);
                    }
                    return;
                }
                if let Ok(Some(saved_passphrase)) = result {
                    DeviceOps(&ctx).submit_volume_unlock(
                        current,
                        saved_passphrase,
                        UnlockSource::Keyring,
                        post_unlock,
                    );
                } else {
                    DeviceOps(&ctx).show_unlock_prompt(current, post_unlock, None);
                }
            }));
        });
    }

    fn show_unlock_prompt(
        &self,
        volume: volumes::Volume,
        post_unlock: PostUnlock,
        initial_error: Option<String>,
    ) {
        let ctx = self.0.clone();
        let target_volume = volume.clone();
        self.0
            .unlock_volume_prompt(volume, initial_error, move |submission| {
                DeviceOps(&ctx).submit_volume_unlock(
                    target_volume.clone(),
                    submission.passphrase,
                    UnlockSource::Prompt {
                        remember: submission.remember_in_keyring,
                    },
                    post_unlock,
                );
            });
    }

    fn submit_volume_unlock(
        &self,
        volume: volumes::Volume,
        passphrase: String,
        source: UnlockSource,
        post_unlock: PostUnlock,
    ) {
        let crypto_uuid = volume.crypto_uuid.clone();
        let volume_name = volume.name.clone();
        let volume_id = volume.id.clone();
        let remember = matches!(source, UnlockSource::Prompt { remember: true });
        let from_keyring = matches!(source, UnlockSource::Keyring);
        let passphrase_to_save = remember.then(|| passphrase.clone());
        let report_rx = match self.0.0.volumes.operate(DeviceAction::Unlock {
            volume: volume_id.clone(),
            passphrase,
            mount_after: post_unlock.mount_after(),
        }) {
            Ok(rx) => rx,
            Err(error) => {
                self.report_device_error(error);
                return;
            }
        };
        let weak = self.0.downgrade();
        self.0.0.owner.with(|| {
            drop(spawn_local(async move {
                let Ok(report) = report_rx.await else {
                    return;
                };
                let Some(ctx) = weak.upgrade() else {
                    return;
                };
                let devices = DeviceOps(&ctx);
                match report.outcome {
                    volumes::OperationOutcome::Completed(outcome) => {
                        if let (Some(uuid), Some(secret)) = (crypto_uuid, passphrase_to_save) {
                            devices.save_volume_passphrase(uuid, volume_name, secret);
                        }
                        if let Some(new_tab) = post_unlock.open_new_tab()
                            && let Some(unlocked) =
                                outcome.unlocked_object.as_deref().and_then(|object| {
                                    ctx.0
                                        .volumes
                                        .snapshot_untracked()
                                        .volume_by_object(object)
                                        .cloned()
                                })
                            && !unlocked.mount_points.is_empty()
                        {
                            let location = Location::Volume {
                                identity: Rows::volume_identity(&unlocked),
                                relative: OsString::new(),
                            };
                            let navigator = Navigator(&ctx);
                            if new_tab {
                                navigator.new_tab(Some(location));
                            } else {
                                navigator.open(location);
                            }
                            if let Some(refresh_error) = report.refresh_error {
                                ctx.report_notice(format!(
                                    "{}: {refresh_error}",
                                    i18n::text_untracked("device-unlocked")
                                ));
                            } else {
                                ctx.report_success(i18n::text_untracked("device-unlocked"));
                            }
                            return;
                        }
                        if let Some(refresh_error) = report.refresh_error {
                            ctx.report_notice(format!(
                                "{}: {refresh_error}",
                                i18n::text_untracked("device-unlocked")
                            ));
                        } else {
                            ctx.report_success(i18n::text_untracked("device-unlocked"));
                        }
                        Navigator(&ctx).refresh();
                    }
                    volumes::OperationOutcome::Partial { progress, error } => {
                        if progress.unlocked_object.is_some()
                            && let (Some(uuid), Some(secret)) = (crypto_uuid, passphrase_to_save)
                        {
                            devices.save_volume_passphrase(uuid, volume_name, secret);
                        }
                        devices.report_partial_outcome(&progress, &error);
                        Navigator(&ctx).refresh();
                    }
                    volumes::OperationOutcome::Failed(volumes::Error::IncorrectPassphrase) => {
                        if from_keyring && let Some(uuid) = crypto_uuid {
                            Gds::current().with(|| {
                                Gds::current().tasks().spawn_ui(
                                    "Remove stale encrypted volume passphrase",
                                    async move {
                                        let _ = keyring::delete_volume_passphrase(&uuid).await;
                                    },
                                    |_| {},
                                );
                            });
                        }
                        let current = ctx
                            .0
                            .volumes
                            .snapshot_untracked()
                            .volume(&volume_id)
                            .cloned()
                            .unwrap_or(volume);
                        if current.locked {
                            let error_key = if from_keyring {
                                "device-unlock-saved-passphrase-failed"
                            } else {
                                "device-unlock-incorrect-passphrase"
                            };
                            devices.show_unlock_prompt(
                                current,
                                post_unlock,
                                Some(i18n::text_untracked(error_key)),
                            );
                        } else {
                            devices.report_device_error(volumes::Error::IncorrectPassphrase);
                        }
                    }
                    volumes::OperationOutcome::Failed(error) => {
                        devices.report_device_error(error);
                        Navigator(&ctx).refresh();
                    }
                }
            }));
        });
    }

    fn save_volume_passphrase(&self, uuid: String, volume_name: String, passphrase: String) {
        let weak = self.0.downgrade();
        Gds::current().with(|| {
            Gds::current().tasks().spawn_ui(
                "Save encrypted volume passphrase",
                async move { keyring::store_volume_passphrase(&uuid, &volume_name, &passphrase).await },
                move |result| {
                    let Some(ctx) = weak.upgrade() else {
                        return;
                    };
                    match result {
                        Ok(Ok(())) | Ok(Err(keyring::Error::Dismissed)) => {}
                        Ok(Err(error)) => {
                            ctx.report_notice(format!(
                                "{}: {error}",
                                i18n::text_untracked("device-unlock-keyring-save-failed")
                            ));
                        }
                        Err(error) => {
                            ctx.report_notice(format!(
                                "{}: {error}",
                                i18n::text_untracked("device-unlock-keyring-save-failed")
                            ));
                        }
                    }
                },
            );
        });
    }

    pub(in crate::pages::workspace) fn forget_volume_passphrase(&self, uuid: String) {
        let weak = self.0.downgrade();
        Gds::current().with(|| {
            Gds::current().tasks().spawn_ui(
                "Forget encrypted volume passphrase",
                async move { keyring::delete_volume_passphrase(&uuid).await },
                move |result| {
                    let Some(ctx) = weak.upgrade() else {
                        return;
                    };
                    match result {
                        Ok(Ok(true)) => {
                            ctx.report_success(i18n::text_untracked("device-passphrase-forgotten"));
                        }
                        Ok(Ok(false)) => {
                            ctx.report_notice(i18n::text_untracked("device-passphrase-none"));
                        }
                        Ok(Err(keyring::Error::Dismissed)) => {}
                        Ok(Err(keyring::Error::Unavailable)) => {
                            ctx.report_notice(i18n::text_untracked("device-keyring-unavailable"));
                        }
                        Ok(Err(error)) => {
                            ctx.report_notice(format!(
                                "{}: {error}",
                                i18n::text_untracked("device-operation-failed")
                            ));
                        }
                        Err(error) => {
                            ctx.report_notice(format!(
                                "{}: {error}",
                                i18n::text_untracked("device-operation-failed")
                            ));
                        }
                    }
                },
            );
        });
    }
}
