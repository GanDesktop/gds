use zgui::prelude::*;
use zgui::reactive::{Mounted, RwSignal};

use super::{CheckboxSize, CheckboxState, bool_binding};

#[test]
fn bool_binding_roundtrips_checked_state() {
    zgui::reactive::install().ok();
    let scope = Mounted::new();
    scope.with(|| {
        let done = RwSignal::new_local(false);
        let binding = bool_binding(Signal::from(done), move |v| done.set(v));
        assert_eq!(binding.get_untracked(), Some(CheckboxState::No));
        binding.write(CheckboxState::Yes);
        assert!(done.get_untracked());
        assert_eq!(binding.get_untracked(), Some(CheckboxState::Yes));
        binding.write(CheckboxState::Mixed);
        assert!(!done.get_untracked());
        assert_eq!(CheckboxSize::Sm.as_str(), "sm");
        assert_eq!(CheckboxSize::Md.as_str(), "md");
    });
    scope.unmount();
}
