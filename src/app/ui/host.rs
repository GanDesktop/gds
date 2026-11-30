//! Lazily attach shared window state to the owner that provided the view host.
use zgui::reactive::{
    LocalStorage, Owner, StoredValue, prelude::*, provide_local_context, use_local_context,
};
use zgui::view::{HostHandle, current_host};

#[derive(Clone)]
struct Entry<T: 'static>(StoredValue<(Option<HostHandle>, T), LocalStorage>);

fn same_host(left: Option<&HostHandle>, right: Option<&HostHandle>) -> bool {
    match (left, right) {
        (Some(a), Some(b)) => a.ptr_eq(b),
        (None, None) => true,
        _ => false,
    }
}

/// Standalone components in the same document share state even if they are siblings.
/// A nested document (for example an offscreen snapshot) has its own host.
pub(crate) fn state<T: Clone + Default + 'static>() -> Option<T> {
    let mut owner = Owner::current()?;
    let host = current_host();
    if let Some(entry) = use_local_context::<Entry<T>>()
        && let Some((registered, value)) = entry.0.try_get_value()
        && same_host(registered.as_ref(), host.as_ref())
    {
        return Some(value);
    }
    while let Some(parent) = owner.parent() {
        if !same_host(parent.with(current_host).as_ref(), host.as_ref()) {
            break;
        }
        owner = parent;
    }
    Some(owner.with(|| {
        let value = T::default();
        provide_local_context(Entry(StoredValue::new_local((host, value.clone()))));
        value
    }))
}
