use zgui::prelude::*;
use zgui::reactive::UnsyncCallback;
use zgui::view;

use super::DisclosureProps;

#[test]
fn headless_disclosure_click_toggles_open_and_updates_expanded_a11y() {
    use std::cell::RefCell;
    use std::rc::Rc;

    use zgui::geom::Point;
    use zgui::platform::{AppHandler, PlatformError, SurfaceEvent};
    use zgui::vocab::{Modifiers, PointerAction, PointerButton, PointerEvent, Timestamp};
    use zgui_platform_headless::Harness;

    use crate::app::test_support::noop_renderer;

    let events: Rc<RefCell<Vec<bool>>> = Rc::new(RefCell::new(Vec::new()));
    let hdr_slot: Rc<RefCell<Option<NodeRef>>> = Rc::new(RefCell::new(None));
    let events_view = Rc::clone(&events);
    let hdr_slot_view = Rc::clone(&hdr_slot);
    let events_check = Rc::clone(&events);
    let hdr_slot_check = Rc::clone(&hdr_slot);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.pump();
        if let Some(surface) = harness.platform().offscreens().first() {
            surface.set_a11y_listener(true);
        }
        harness.settle(4);

        let click_header = |harness: &mut Harness<Box<dyn AppHandler>>| {
            let node = hdr_slot_check.borrow().expect("header ref bound");
            let bounds = node.window_bounds().expect("header bounds laid out");
            let scale = node.scale().max(1.0);
            let cx = (bounds.origin.x.0 + bounds.size.width.0 * 0.5) / scale;
            let cy = (bounds.origin.y.0 + bounds.size.height.0 * 0.5) / scale;
            let at = Point::new(zgui::geom::CssPx(cx), zgui::geom::CssPx(cy));
            for (action, event) in [
                (PointerAction::Moved, PointerEvent::mouse(at)),
                (
                    PointerAction::Pressed,
                    PointerEvent::mouse(at).with_button(PointerButton::Primary),
                ),
                (
                    PointerAction::Released,
                    PointerEvent::mouse(at).with_button(PointerButton::Primary),
                ),
            ] {
                harness.deliver_to_first(SurfaceEvent::Pointer {
                    action,
                    event,
                    modifiers: Modifiers::NONE,
                    timestamp: Timestamp::ORIGIN,
                });
            }
            harness.settle(4);
        };

        click_header(&mut harness);
        assert_eq!(*events_check.borrow(), vec![true]);

        click_header(&mut harness);
        assert_eq!(*events_check.borrow(), vec![true, false]);

        let offscreen = harness.platform().offscreens()[0].clone();
        let expanded_states: Vec<Option<bool>> = offscreen
            .a11y_log()
            .iter()
            .flat_map(|u| u.nodes.iter())
            .filter(|(_, n)| format!("{:?}", n.role()) == "Button")
            .map(|(_, n)| n.is_expanded())
            .collect();
        assert!(
            expanded_states.contains(&Some(true)) && expanded_states.contains(&Some(false)),
            "expected expanded states true and false in {expanded_states:?}"
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_title("disclosure-test")
        .with_size(400.0, 240.0)
        .with_renderer(Box::new(noop_renderer))
        .run_on(driver, move || {
            let hdr_ref = NodeRef::new();
            *hdr_slot_view.borrow_mut() = Some(hdr_ref);
            let on_change = Rc::clone(&events_view);
            view! {
                Disclosure(
                    show_icon = true,
                    on_open_change = UnsyncCallback::new(move |next| on_change.borrow_mut().push(next)),
                    header = move || AnyView::new(view! { text(node_ref = hdr_ref) {"Details"} }),
                    content = || AnyView::new(view! { text {"Hidden payload"} }),
                )
            }
        })
        .expect("headless disclosure test ran");
}
