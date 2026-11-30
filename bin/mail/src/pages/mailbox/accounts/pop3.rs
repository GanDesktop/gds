mod form;
use super::{Page, Panel, text};
use crate::{
    entities::pop3::{Preview, Source},
    features::transport::pop3,
};
use gds::ui::{
    button::{ButtonProps, ButtonSize, ButtonVariant},
    icon::IconName,
    settings::{SettingActionsProps, SettingLabelProps, SettingRowProps},
};
use uuid::Uuid;
use zgui::prelude::*;
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Route {
    List,
    New,
    Details(Uuid),
    Edit(Uuid),
    Preview(Uuid),
    Remove(Uuid),
}
#[derive(Clone, Copy)]
struct Manager {
    page: Page,
    route: RwSignal<Route>,
    sources: RwSignal<Vec<Source>, LocalStorage>,
    preview: RwSignal<Option<Preview>, LocalStorage>,
    offset: RwSignal<usize>,
}
pub(super) fn view(page: Page) -> AnyView {
    let m = Manager {
        page,
        route: RwSignal::new(Route::List),
        sources: RwSignal::new_local(vec![]),
        preview: RwSignal::new_local(None),
        offset: RwSignal::new(0),
    };
    m.load(Route::List);
    AnyView::new(view! {for route in move||[m.route.get()],key=|r:&Route|*r {
        {{match route {
            Route::List=>m.list(),Route::New=>form::view(m,None),
            Route::Details(id)=>m.details(id),Route::Edit(id)=>form::view(m,m.find(id)),Route::Preview(id)=>m.review(id),Route::Remove(id)=>m.remove(id)
        }}}
    }})
}
impl Manager {
    fn find(self, id: Uuid) -> Option<Source> {
        self.sources
            .with_untracked(|s| s.iter().find(|p| p.id == id).cloned())
    }
    fn go(self, route: Route) {
        self.page.notice.set(String::new());
        self.route.set(route);
    }
    fn load(self, route: Route) {
        self.page
            .task("List POP3 accounts", pop3::list, move |all| {
                self.sources.set(all);
                self.go(route);
            });
    }
    fn online(self) -> Signal<bool, LocalStorage> {
        Signal::derive_local(move || self.page.busy.get() || self.page.mail.offline.get())
    }
    fn list(self) -> AnyView {
        let actions = AnyView::new(
            view! {Button(icon=IconName::Plus,size=ButtonSize::Sm,on:click=move |_|self.go(Route::New)){{text("mail-pop-add")}}},
        );
        let body = AnyView::new(view! {column(class="mail-accounts-body"){
            text(class="mail-account-secondary"){{text("mail-pop-about")}}
            for p in move||self.sources.get(),key=|p:&Source|(p.id,p.revision){{{self.row(p)}}}
        }});
        self.page.screen(
            text("mail-pop-title"),
            self.page.back_to("mail-settings-back-accounts", move || {
                self.page.go(Panel::List)
            }),
            actions,
            body,
        )
    }
    fn row(self, p: Source) -> AnyView {
        let id = p.id;
        AnyView::new(view! {SettingRow{
            SettingLabel{text(class="mail-account-name"){{p.settings.name}}text(class="mail-account-secondary"){{format!("{} · {}",p.settings.endpoint.user,p.settings.endpoint.host)}}}
            SettingActions{Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|self.go(Route::Details(id))){{text("mail-pop-manage")}}}
        }})
    }
    fn details(self, id: Uuid) -> AnyView {
        let Some(p) = self.find(id) else {
            return self.list();
        };
        let sync = move || {
            self.page.task(
                "Download POP3 originals",
                move || pop3::sync(id),
                move |r| {
                    self.page.mail.archive.refresh_current(self.page.mail);
                    self.page.notice.set(gds::t_untracked!(
                        "mail-pop-synced",
                        new = r.downloaded as i64,
                        known = r.present as i64,
                        pending = r.pending as i64
                    ));
                },
            )
        };
        let preview = move || {
            self.page.task(
                "Preview POP3 retention",
                move || pop3::preview(id),
                move |plan| {
                    self.offset.set(0);
                    self.preview.set(Some(plan));
                    self.go(Route::Preview(id));
                },
            )
        };
        let policy = match p.settings.keep_days {
            Some(days) => gds::t_untracked!("mail-pop-days", days = i64::from(days)),
            None => text("mail-pop-forever"),
        };
        let account = format!(
            "{} · {}:{} · {}",
            p.settings.endpoint.user,
            p.settings.endpoint.host,
            p.settings.endpoint.port,
            p.settings.endpoint.security.wire()
        );
        let actions = AnyView::new(
            view! {Button(size=ButtonSize::Sm,icon=IconName::Download,disabled=self.online(),on:click=move |_|sync()){{text("mail-pop-receive")}}},
        );
        let body = AnyView::new(view! {column(class="mail-accounts-body"){
            text{{account}}
            text{{gds::t_untracked!("mail-pop-limit",window=i64::from(p.settings.window))}}
            text{{policy}}
            row(class="mail-accounts-actions"){
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=self.online(),on:click=move |_|preview()){{text("mail-pop-preview")}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_| self.go(Route::Edit(id))){{text("mail-pop-configure")}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|self.page.task("Open POP3 archive",move || pop3::destination(id),move |folder|self.page.mail.archive.show_folder(self.page.mail,folder))){{text("mail-pop-archive")}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|self.go(Route::Remove(id))){{text("mail-pop-remove")}}
            }
        }});
        self.page.screen(
            p.settings.name,
            self.page
                .back_to("mail-settings-back-pop-accounts", move || {
                    self.go(Route::List)
                }),
            actions,
            body,
        )
    }
    fn review(self, id: Uuid) -> AnyView {
        let Some(plan) = self.preview.get_untracked() else {
            return self.details(id);
        };
        let token = plan.token;
        let count = plan.rows.len();
        let submit = move || {
            self.page.task(
                "Apply reviewed POP3 deletion",
                move || pop3::apply(id, token),
                move |n| {
                    self.preview.set(None);
                    self.go(Route::Details(id));
                    self.page
                        .notice
                        .set(gds::t_untracked!("mail-pop-deleted", count = n as i64));
                },
            )
        };
        let actions = AnyView::new(
            view! {Button(size=ButtonSize::Sm,variant=ButtonVariant::Destructive,disabled=Signal::derive_local(move||self.page.busy.get() || self.page.mail.offline.get() || count==0),on:click=move |_|submit()){{text("mail-pop-confirm")}}},
        );
        let body = AnyView::new(view! {column(class="mail-accounts-body"){
            text{{gds::t_untracked!("mail-pop-review-count",count=count as i64)}}
            {move ||plan.rows.iter().skip(self.offset.get()).take(25).cloned().map(|r|view!{SettingRow{SettingLabel{
                text(class="mail-account-name"){{r.subject.clone()}}
                text(class="mail-account-secondary"){{format!("UIDL {} · {} B",r.uidl,r.bytes)}}
            }}}.into_view()).collect::<Vec<_>>()}
            row(class="mail-accounts-actions"){
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,disabled=Signal::derive_local(move||self.offset.get()==0),on:click=move |_|self.offset.update(|o|*o=o.saturating_sub(25))){{text("mail-pop-prev")}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,disabled=Signal::derive_local(move||self.offset.get()+25>=count),on:click=move |_|self.offset.update(|o|*o+=25)){{text("mail-pop-next")}}
            }
        }});
        self.page.screen(
            text("mail-pop-preview"),
            self.page
                .back_to("mail-settings-back-pop-details", move || {
                    self.go(Route::Details(id))
                }),
            actions,
            body,
        )
    }
    fn remove(self, id: Uuid) -> AnyView {
        let actions = AnyView::new(
            view! {Button(size=ButtonSize::Sm,on:click=move |_|self.page.task("Forget POP3 account",move||pop3::remove(id),move|()|self.load(Route::List))){{text("mail-pop-remove")}}},
        );
        self.page.screen(
            text("mail-pop-remove"),
            self.page
                .back_to("mail-settings-back-pop-details", move || {
                    self.go(Route::Details(id))
                }),
            actions,
            AnyView::new(view! {text{{text("mail-pop-remove-detail")}}}),
        )
    }
}
