//! Account-bound collection management in the agenda window.
use super::*;
use crate::{
    entities::calendar::dav::{Occurrence, Snapshot, Source},
    features::calendar::dav as service,
};
use anyhow::Result;
use gds::ui::field::InputFieldProps;

#[derive(Clone)]
struct Detail {
    source: Source,
    snapshot: Snapshot,
    denied: i64,
}
#[derive(Clone, Default)]
enum Section {
    #[default]
    List,
    Add,
    Calendar(Detail),
    Edit(Source, Occurrence),
    Forget(Detail),
    Cancel(Source, Occurrence),
    Credentials(Source),
}
#[derive(Clone, Copy)]
struct Page {
    display: super::Preferences,
    account: StoredValue<Account, LocalStorage>,
    offline: RwSignal<bool>,
    page: RwSignal<usize>,
    sources: RwSignal<Vec<Source>>,
    section: RwSignal<Section>,
    busy: RwSignal<bool>,
    notice: RwSignal<String>,
    name: RwSignal<String>,
    url: RwSignal<String>,
    login: RwSignal<String>,
    pass: RwSignal<String>,
    time: RwSignal<String>,
    minutes: RwSignal<String>,
}
pub(super) fn show(a: Account, offline: RwSignal<bool>, display: super::Preferences) {
    if let Some(windows) = try_use_windows() {
        windows.open(
            gds::ui::window::workspace_options(text("mail-caldav-title"), None),
            move || {
                let p = Page {
                    display,
                    account: StoredValue::new_local(a.clone()),
                    offline,
                    page: RwSignal::new(0),
                    sources: RwSignal::new(Vec::new()),
                    section: RwSignal::new(Section::List),
                    busy: RwSignal::new(false),
                    notice: RwSignal::new(String::new()),
                    name: RwSignal::new(String::new()),
                    url: RwSignal::new(String::new()),
                    login: RwSignal::new(String::new()),
                    pass: RwSignal::new(String::new()),
                    time: RwSignal::new(String::new()),
                    minutes: RwSignal::new("15".into()),
                };
                p.list();
                AnyView::new(view! {Frame(without_sidebar=true){{p.view()}}})
            },
        );
    }
}
fn detail(a: &Account, s: Source) -> Result<Section> {
    let (snapshot, denied) = service::cached(a, &s.id)?;
    Ok(Section::Calendar(Detail {
        source: s,
        snapshot,
        denied,
    }))
}
impl Page {
    fn job<T: Send + 'static>(
        self,
        f: impl FnOnce(Account) -> Result<T> + Send + 'static,
        finish: impl FnOnce(T) + 'static,
    ) {
        if self.busy.get_untracked() {
            return;
        }
        self.busy.set(true);
        self.notice.set(text("mail-calendar-loading"));
        let a = self.account.get_value();
        let task = Gds::current()
            .tasks()
            .scope()
            .spawn_blocking_named("Calendar operation", move || f(a));
        drop(zgui::task::spawn_local(async move {
            let result = task
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
            if self.busy.try_get_untracked().is_none() {
                return;
            }
            self.busy.set(false);
            match result {
                Ok(v) => {
                    self.notice.set(String::new());
                    finish(v);
                }
                Err(e) => self.notice.set(e),
            }
        }));
    }
    fn list(self) {
        self.pass.set(String::new());
        self.job(
            |a| service::sources(&a),
            move |s| {
                self.sources.set(s);
                self.section.set(Section::List);
            },
        );
    }
    fn open(self, s: Source) {
        self.page.set(0);
        self.pass.set(String::new());
        self.job(move |a| detail(&a, s), move |v| self.section.set(v));
    }
    fn remote(self, s: Source, action: impl FnOnce(&Account, &str) -> Result<()> + Send + 'static) {
        self.job(
            move |a| {
                let error = action(&a, &s.id).err().map(|e| e.to_string());
                Ok((detail(&a, s)?, error))
            },
            move |(v, error)| {
                self.pass.set(String::new());
                self.section.set(v);
                if let Some(e) = error {
                    self.notice.set(e)
                }
            },
        );
    }
    fn refresh(self, s: Source, secret: Option<String>) {
        self.remote(s, move |a, id| service::refresh(a, id, secret.as_deref()));
    }
    fn apply(self, s: Source, event: Occurrence, action: &'static str, value: String) {
        self.remote(s, move |a, id| service::edit(a, id, &event, action, &value));
    }
    fn button(self, label: &'static str, net: bool, action: impl Fn() + 'static) -> AnyView {
        AnyView::new(
            view! {Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||self.busy.get()||net&&self.offline.try_get().unwrap_or(true)),on:click=move|_|action()){{text(label)}}},
        )
    }
    fn field(self, label: &'static str, value: RwSignal<String>, secret: bool) -> AnyView {
        AnyView::new(view! {column(class="mail-caldav-field"){
            text(class="mail-calendar-caption"){{text(label)}}InputField(value=zgui_ui_primitives::Binding::controlled(Signal::derive_local(move||value.get()),move|v|value.set(v)),compact=true,label=text(label),secure=Signal::stored_local(secret)){}
        }})
    }
    fn view(self) -> AnyView {
        let win = try_use_window();
        AnyView::new(view! {column(class="mail-agenda"){
            row(class="mail-agenda-bar"){text(class="mail-agenda-title"){{text("mail-caldav-title")}}
                Button(variant=ButtonVariant::Ghost,size=ButtonSize::Sm,on:click=move|_|{if let Some(w)=&win{w.close()}}){{text("mail-meeting-close")}}
            }
            {move||self.offline.try_get().unwrap_or(true).then(||view!{text(class="mail-search-status"){{text("mail-caldav-offline")}}})}
            {move||(!self.notice.get().is_empty()).then(||view!{text(class="mail-search-status",a11y:role=Role::Status){{self.notice.get()}}})}
            scroll(class="mail-agenda-rows"){column{{move||match self.section.get(){
                Section::List=>self.catalogue(),Section::Add=>self.add(),Section::Calendar(d)=>self.calendar(d),
                Section::Edit(d,e)=>self.edit(d,e),Section::Forget(d)=>self.forget(d),Section::Cancel(s,e)=>self.confirm(s,e),Section::Credentials(s)=>self.credentials(s)
            }}}}
        }})
    }
    fn catalogue(self) -> AnyView {
        AnyView::new(view! {column(class="mail-agenda-row"){
            {self.button("mail-caldav-add",true,move||{self.name.set(String::new());self.url.set(String::new());self.login.set(String::new());self.pass.set(String::new());self.section.set(Section::Add);})}
            {self.sources.with(|s|s.is_empty()).then(||view!{text(class="mail-search-status"){{text("mail-caldav-empty")}}})}
            {self.sources.get().into_iter().map(|s|{let name=s.name.clone();AnyView::new(view!{Button(variant=ButtonVariant::Ghost,on:click=move|_|self.open(s.clone())){{name}}})}).collect::<Vec<_>>()}
        }})
    }
    fn add(self) -> AnyView {
        AnyView::new(view! {column(class="mail-agenda-row"){
            {self.field("mail-caldav-name",self.name,false)}{self.field("mail-caldav-url",self.url,false)}
            {self.field("mail-caldav-login",self.login,false)}{self.field("mail-caldav-password",self.pass,true)}
            row(class="mail-calendar-tools"){
                {self.button("mail-caldav-connect",true,move||{
                    let(name,url,login,pass)=(self.name.get_untracked(),self.url.get_untracked(),self.login.get_untracked(),self.pass.get_untracked());
                    self.job(move|a|detail(&a,service::add(&a,&name,&url,&login,&pass)?),move|v|{self.pass.set(String::new());self.section.set(v);});})}
                {self.button("mail-caldav-back",false,move||self.list())}
            }
        }})
    }
    fn calendar(self, d: Detail) -> AnyView {
        let source = d.source.clone();
        let s = source.clone();
        let reconnect = source.clone();
        let forget = d.clone();
        let pages = d.snapshot.rows.len().div_ceil(25);
        let page = self.page.get().min(pages.saturating_sub(1));
        let edit = d.denied == 0 && d.snapshot.writable != Some(false);
        AnyView::new(view! {column(class="mail-agenda-row"){
            text(class="mail-calendar-title"){{source.name.clone()}}
            text(class="mail-calendar-caption"){{text(if d.denied==2{"mail-caldav-denied"}else if d.denied==1||d.snapshot.writable==Some(false){"mail-caldav-read-only"}else{"mail-caldav-window"})}}
            row(class="mail-calendar-tools"){
                {self.button("mail-caldav-back",false,move||self.list())}
                {self.button("mail-meeting-refresh",true,move||self.refresh(s.clone(),None))}
                {(!source.login.is_empty()).then(||self.button("mail-caldav-credentials",true,move||{self.pass.set(String::new());self.section.set(Section::Credentials(reconnect.clone()));}))}
                {self.button("mail-caldav-forget",false,move||self.section.set(Section::Forget(forget.clone())))}
            }
            {d.snapshot.rows.is_empty().then(||view!{text(class="mail-search-status"){{text("mail-caldav-no-events")}}})}
            {(pages>1).then(||AnyView::new(view!{row(class="mail-calendar-tools"){
                {(page>0).then(||self.button("mail-preview-previous",false,move||self.page.set(page-1)))}
                text{{format!("{} / {}",page+1,pages)}}
                {(page+1<pages).then(||self.button("mail-preview-next",false,move||self.page.set(page+1)))}
            }}))}
            {d.snapshot.rows.iter().skip(page*25).take(25).map(|e|{
                let event=e.clone();let event_source=source.clone();let (name,range)=(e.title.clone(),format!("{} → {}",display_time(self.display, &e.start),display_time(self.display, &e.end)));
                let alarms=e.alarms.iter().map(|&t|self.display.epoch(t)).collect::<Vec<_>>().join(" · ");
                AnyView::new(view!{column(class="mail-caldav-event"){
                    text(class="mail-calendar-title"){{name}}text{{range}}
                    {(!alarms.is_empty()).then(||view!{text(class="mail-calendar-caption"){{format!("{} · {alarms}",text("mail-caldav-alarm"))}}})}
                    {(edit&&e.editable).then(||self.button("mail-caldav-edit",true,move||{
                        let e=event.clone();let s=event_source.clone();self.time.set(e.start.clone());self.minutes.set("15".to_string());
                        self.section.set(Section::Edit(s,e));
                    }))}
                }})
            }).collect::<Vec<_>>()}
        }})
    }
    fn edit(self, source: Source, e: Occurrence) -> AnyView {
        let (s1, s2, s3) = (source.clone(), source.clone(), source.clone());
        let (e1, e2, e3) = (e.clone(), e.clone(), e.clone());
        AnyView::new(
            view! {column(class="mail-agenda-row"){text(class="mail-calendar-title"){{e.title}}
                text{{e.start}}{self.field("mail-caldav-when",self.time,false)}
                {self.button("mail-caldav-move",true,move||self.apply(s1.clone(),e1.clone(),"move",self.time.get_untracked()))}
                {self.field("mail-caldav-minutes",self.minutes,false)}
                {self.button("mail-caldav-save-alarm",true,move||self.apply(s2.clone(),e2.clone(),"alarm",self.minutes.get_untracked()))}
                row(class="mail-calendar-tools"){
                    {self.button("mail-caldav-cancel",true,move||self.section.set(Section::Cancel(s3.clone(),e3.clone())))}
                    {self.button("mail-caldav-back",false,move||self.open(source.clone()))}
                }
            }},
        )
    }
    fn credentials(self, s: Source) -> AnyView {
        let src = s.clone();
        AnyView::new(view! {column(class="mail-agenda-row"){
            text(class="mail-calendar-title"){{s.name.clone()}}
            {self.field("mail-caldav-password",self.pass,true)}
            row(class="mail-calendar-tools"){
                {self.button("mail-caldav-reconnect",true,move||self.refresh(src.clone(),Some(self.pass.get_untracked())))}
                {self.button("mail-caldav-back",false,move||self.open(s.clone()))}
            }
        }})
    }
    fn confirm(self, s: Source, e: Occurrence) -> AnyView {
        let (source, occurrence) = (s.clone(), e.clone());
        AnyView::new(view! {column(class="mail-agenda-row"){
            text(class="mail-calendar-title"){{e.title.clone()}}
            text{{e.start.clone()}}text{{text("mail-caldav-cancel-question")}}
            row(class="mail-calendar-tools"){
                {self.button("mail-caldav-cancel",true,move||self.apply(source.clone(),occurrence.clone(),"cancel",String::new()))}
                {self.button("mail-caldav-back",false,move||self.section.set(Section::Edit(s.clone(),e.clone())))}
            }
        }})
    }
    fn forget(self, d: Detail) -> AnyView {
        let src = d.source.clone();
        AnyView::new(
            view! {column(class="mail-agenda-row"){text{{text("mail-caldav-forget-question")}}
                row(class="mail-calendar-tools"){
                    {self.button("mail-caldav-forget",false,move||{let id=src.id.clone();self.job(move|a|{service::forget(&a,&id)?;service::sources(&a)},move|v|{self.sources.set(v);self.section.set(Section::List);});})}
                    {self.button("mail-caldav-back",false,move||self.open(d.source.clone()))}
                }
            }},
        )
    }
}

fn display_time(display: super::Preferences, value: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(value)
        .map(|t| display.epoch(t.timestamp()))
        .unwrap_or_else(|_| value.replace('T', " "))
}
