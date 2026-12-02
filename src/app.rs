//! Native application services shared across windows on one UI thread.
use std::{cell::Cell, rc::Rc};
use zgui::reactive::{
    LocalStorage, Owner, StoredValue, on_cleanup_local, prelude::GetValue, provide_local_context,
    use_local_context,
};

mod process;
pub use process::ProcessResources;
mod task_manager;
pub use task_manager::Tasks;
#[cfg(feature = "appearance")]
pub mod appearance;
#[cfg(feature = "appearance")]
pub use appearance::Appearance;
#[cfg(feature = "i18n")]
pub mod i18n;
#[cfg(feature = "i18n")]
pub use i18n::I18n;
#[cfg(feature = "ui")]
pub mod bootstrap;
#[cfg(feature = "ui")]
pub mod ui;
#[cfg(feature = "ui")]
pub use ui::Ui;

struct Services {
    #[cfg(feature = "system-fonts")]
    fonts: std::sync::Arc<crate::service::fonts::SystemFonts>,
    #[cfg(feature = "file-inspection")]
    thumbnail_quota: std::sync::Arc<crate::service::file_inspection::ExternalSemaphore>,
    #[cfg(feature = "remote")]
    keyring: std::sync::Arc<crate::service::remote::keyring::Keyring>,
    owner: Owner,
    tasks: Tasks,
    #[cfg(feature = "appearance")]
    appearance: Appearance,
    #[cfg(feature = "i18n")]
    i18n: I18n,
    #[cfg(feature = "ui")]
    ui: Ui,
}

// The owner holds the service registry. The UI thread only remembers how to find it.
type RootServices = StoredValue<Rc<Services>, LocalStorage>;

#[derive(Clone, Copy)]
struct RootContext(RootServices);

thread_local! {
    static CURRENT: Cell<Option<RootServices>> = const { Cell::new(None) };
}

/// An application-owned UI-thread service retained until the GDS application owner unmounts.
pub struct ApplicationService<T: 'static>(StoredValue<T, LocalStorage>);

impl<T: 'static> Clone for ApplicationService<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: 'static> Copy for ApplicationService<T> {}

impl<T: Clone + 'static> ApplicationService<T> {
    /// Register `service` in the active reactive owner's local context.
    pub fn install(service: T) {
        provide_local_context(Self(StoredValue::new_local(service)));
    }

    /// Retrieve the installed service from the current reactive owner chain, if still mounted.
    pub fn get() -> Option<T> {
        use_local_context::<Self>()?.0.try_get_value()
    }
}

/// Shared application services context. Clones point to the same UI-thread registry.
#[derive(Clone)]
pub struct Gds {
    services: Rc<Services>,
}

impl Gds {
    /// Install application services inside the active `zgui` reactive root before opening windows.
    ///
    /// Ensures a process-wide `zgui-tokio` background executor is active, enters `scope`'s Tokio
    /// runtime (when present) on the current UI thread, and exposes `Gds` both as a reactive local
    /// context and on the current UI thread.
    pub fn install(scope: crate::service::task_manager::Scope) -> Self {
        #[cfg(feature = "ui")]
        return Self::install_inner(scope, None, false, None);
        #[cfg(not(feature = "ui"))]
        return Self::install_inner(scope, false, None);
    }

    /// Install application services together with an optional UI log collector.
    #[cfg(feature = "ui")]
    pub fn install_with_logs(
        scope: crate::service::task_manager::Scope,
        logs: Option<crate::service::logs::Store>,
    ) -> Self {
        Self::install_inner(scope, logs, false, None)
    }

    fn install_inner(
        scope: crate::service::task_manager::Scope,
        #[cfg(feature = "ui")] logs: Option<crate::service::logs::Store>,
        process_lifetime: bool,
        _process: Option<&ProcessResources>,
    ) -> Self {
        let owner = Owner::current().expect("install GDS inside the application reactive root");
        process::bind_background_executor(&scope, process_lifetime);
        if let Some(handle) = scope.runtime_handle() {
            zgui::tokio::enter_here(handle.clone());
        }
        let tasks_scope = scope.clone();
        let tasks = Tasks::new(scope, owner.clone());
        #[cfg(feature = "system-fonts")]
        let fonts = _process.map(|p| p.fonts.clone()).unwrap_or_default();
        #[cfg(feature = "appearance")]
        let appearance = fonts.scope(|| {
            Appearance::new(
                owner.clone(),
                tasks.clone(),
                _process
                    .map(|p| p.desktop_appearance.clone())
                    .unwrap_or_default(),
            )
        });
        #[cfg(feature = "ui")]
        let ui = Ui::new(
            logs,
            owner.clone(),
            tasks.clone(),
            appearance.desktop().clone(),
        );
        let services = Rc::new(Services {
            #[cfg(feature = "system-fonts")]
            fonts,
            #[cfg(feature = "file-inspection")]
            thumbnail_quota: _process
                .map(|p| p.thumbnail_quota.clone())
                .unwrap_or_default(),
            #[cfg(feature = "remote")]
            keyring: _process.map(|p| p.keyring.clone()).unwrap_or_default(),
            owner,
            tasks,
            #[cfg(feature = "appearance")]
            appearance,
            #[cfg(feature = "i18n")]
            i18n: I18n::new(),
            #[cfg(feature = "ui")]
            ui,
        });
        let root = StoredValue::new_local(services.clone());
        assert!(
            CURRENT.get().is_none(),
            "application services must be installed once per UI thread"
        );
        CURRENT.set(Some(root));
        // Store only the arena handle in local context so the owner does not hold an
        // extra strong reference outside StoredValue; live readers upgrade via try_get_value.
        provide_local_context(RootContext(root));
        on_cleanup_local(move || {
            tasks_scope.cancel();
            CURRENT.set(None);
        });
        Self { services }
    }

    /// Look up the installed [`Gds`] context on the current UI thread, if active.
    pub fn try_current() -> Option<Self> {
        if zgui::reactive::is_ui_thread()
            && let Some(RootContext(root)) = use_local_context::<RootContext>()
        {
            return root.try_get_value().map(|services| Self { services });
        }
        let root = CURRENT.get()?;
        Some(Self {
            services: root.try_get_value()?,
        })
    }

    /// Return the installed [`Gds`] context for the current UI thread.
    pub fn current() -> Self {
        Self::try_current().expect("install GDS services before accessing Gds::current()")
    }

    fn services(&self) -> &Services {
        &self.services
    }

    /// Run `f` under the application-wide reactive owner rather than a single window owner.
    pub fn with<R>(&self, f: impl FnOnce() -> R) -> R {
        self.services().owner.with(f)
    }

    #[cfg(feature = "system-fonts")]
    pub fn fonts(&self) -> std::sync::Arc<crate::service::fonts::SystemFonts> {
        self.services().fonts.clone()
    }

    #[cfg(feature = "file-inspection")]
    pub fn thumbnail_quota(
        &self,
    ) -> std::sync::Arc<crate::service::file_inspection::ExternalSemaphore> {
        self.services().thumbnail_quota.clone()
    }

    #[cfg(feature = "remote")]
    pub fn keyring(&self) -> std::sync::Arc<crate::service::remote::keyring::Keyring> {
        self.services().keyring.clone()
    }

    pub fn tasks(&self) -> &Tasks {
        &self.services().tasks
    }

    #[cfg(feature = "appearance")]
    pub fn appearance(&self) -> &Appearance {
        &self.services().appearance
    }

    #[cfg(feature = "i18n")]
    pub fn i18n(&self) -> &I18n {
        &self.services().i18n
    }

    #[cfg(feature = "ui")]
    pub fn ui(&self) -> &Ui {
        &self.services().ui
    }
}

#[cfg(test)]
mod tests;
