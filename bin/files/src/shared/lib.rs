pub(crate) mod clipboard;
pub(crate) mod selection;

use zgui::reactive::{
    LocalStorage, StoredValue, prelude::GetValue, provide_local_context, use_local_context,
};

/// A Files service retained until the GDS application owner is cleaned up.
#[derive(Clone)]
pub(crate) struct ApplicationService<T: 'static>(StoredValue<T, LocalStorage>);

impl<T: Clone + 'static> ApplicationService<T> {
    pub(crate) fn install(service: T) {
        provide_local_context(Self(StoredValue::new_local(service)));
    }

    pub(crate) fn get() -> Option<T> {
        use_local_context::<Self>()?.0.try_get_value()
    }
}
