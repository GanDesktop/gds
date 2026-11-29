use std::collections::{HashMap, HashSet};

use zgui::{prelude::AnyView, vocab::Role};

use crate::{
    entities::location::volumes,
    pages::workspace::shell::chrome::tests::{click_button, run_browser_harness},
    shared::i18n,
};

fn has_live_button(surface: &zgui_platform_headless::OffscreenSurface, label: &str) -> bool {
    let mut nodes = HashMap::new();
    let mut root = None;
    for update in surface.a11y_log() {
        if let Some(tree) = update.tree {
            root = Some(tree.root);
        }
        for (id, node) in update.nodes {
            nodes.insert(id, node);
        }
    }
    let Some(root_id) = root else {
        return false;
    };
    let mut stack = vec![root_id];
    let mut seen = HashSet::new();
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(node) = nodes.get(&id) else {
            continue;
        };
        if node.is_hidden() {
            continue;
        }
        if node.role() == Role::Button && node.label() == Some(label) {
            return true;
        }
        for &child in node.children() {
            stack.push(child);
        }
    }
    false
}

#[test]
fn compact_task_button_opens_the_list_and_cancels_one_task() {
    let temp = tempfile::tempdir().expect("temporary start directory");
    run_browser_harness(
        temp.path(),
        (640.0, 480.0),
        volumes::Snapshot::default(),
        |browser| AnyView::new(browser.view()),
        |harness, browser| {
            assert_eq!(
                browser.width_tier_untracked(),
                gds::ui::window::WidthTier::Compact
            );
            let files = browser
                .begin_background_task("files", "Copying documents")
                .expect("files task");
            let trash = browser
                .begin_background_task("trash", "Emptying Trash")
                .expect("trash task");
            harness.settle(8);

            click_button(harness, &i18n::text_untracked("tasks-title"));
            click_button(harness, &i18n::text_untracked("operation-cancel"));
            assert_ne!(files.is_cancelled(), trash.is_cancelled());
        },
    );
}

#[test]
fn non_cancellable_task_hides_cancel_button_and_refuses_cancellation() {
    let temp = tempfile::tempdir().expect("temporary start directory");
    run_browser_harness(
        temp.path(),
        (640.0, 480.0),
        volumes::Snapshot::default(),
        |browser| AnyView::new(browser.view()),
        |harness, browser| {
            let ctx = browser.context();
            let lease = ctx
                .acquire_atomic_task("remote-task-1", "Renaming remote file")
                .expect("atomic task lease");
            harness.settle(8);

            click_button(harness, &i18n::text_untracked("tasks-title"));
            let cancel_label = i18n::text_untracked("operation-cancel");
            assert!(
                !has_live_button(&harness.platform().offscreens()[0], &cancel_label),
                "atomic non-cancellable tasks must not render a Cancel button"
            );
            assert!(
                !ctx.cancel_background_task("remote-task-1"),
                "cancelling a non-cancellable task must return false"
            );
            drop(lease);
        },
    );
}
