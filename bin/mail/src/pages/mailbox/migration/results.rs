use super::*;
use crate::features::migration::{PreviewRow, State};
use std::rc::Rc;

const PAGE_SIZE: usize = 5;

fn state_key(state: State) -> &'static str {
    match state {
        State::New => "mail-migration-new",
        State::Existing => "mail-migration-existing",
        State::Duplicate => "mail-migration-duplicate",
        State::Conflict => "mail-migration-conflict",
        State::Unsupported => "mail-migration-unsupported",
        State::Failed => "mail-migration-failed",
    }
}
fn problem(state: State) -> bool {
    matches!(state, State::Conflict | State::Unsupported | State::Failed)
}

fn preview_row(row: &PreviewRow) -> AnyView {
    let from = if row.source.is_empty() {
        text("mail-migration-root")
    } else {
        row.source.clone()
    };
    let target = row.target.clone();
    let detail = row.detail.clone();
    let state = text(state_key(row.state));
    AnyView::new(view! {column(class="mail-migration-row"){
        row(class="mail-migration-rowhead"){
            text(class="mail-migration-item") {{from}}
            text(class="mail-migration-state") {{state}}
        }
        {(!target.is_empty()).then(||AnyView::new(view!{text(class="mail-migration-value") {{gds::t_untracked!("mail-migration-target", value=target)}}}))}
        {(!detail.is_empty()).then(||AnyView::new(view!{text(class="mail-migration-hint") {{detail}}}))}
    }})
}

fn report_row(item: &(String, String), failure: bool) -> AnyView {
    let name = item.0.clone();
    let detail = item.1.clone();
    AnyView::new(view! {column(class="mail-migration-row"){
        row(class="mail-migration-rowhead"){
            text(class="mail-migration-item") {{name}}
            text(class="mail-migration-state") {{text(if failure {"mail-migration-failed"}else{"mail-migration-skipped"})}}
        }
        {(!detail.is_empty()).then(||AnyView::new(view!{text(class="mail-migration-value") {{detail}}}))}
    }})
}

impl Migration {
    fn pager(self, total: usize) -> AnyView {
        let pages = total.div_ceil(PAGE_SIZE);
        if pages < 2 {
            return AnyView::new(());
        }
        AnyView::new(view! {row(class="mail-migration-pager"){
            Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||self.page.get()==0),on:click=move |_|self.page.update(|p|*p=p.saturating_sub(1))) {{text("mail-migration-prev")}}
            text(class="mail-migration-hint") {{move||gds::t_untracked!("mail-migration-page",current=self.page.get()+1,total=pages)}}
            Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||self.page.get()+1>=pages),on:click=move |_|self.page.update(|p|*p=(*p+1).min(pages-1))) {{text("mail-migration-next")}}
        }})
    }

    pub(super) fn review(self, mail: Mailbox) -> AnyView {
        let Some(plan) = self.plan.get_untracked() else {
            return AnyView::new(());
        };
        let total = plan.rows.len();
        let new = plan
            .rows
            .iter()
            .filter(|row| row.state == State::New)
            .count();
        let issues = Rc::new(
            plan.rows
                .iter()
                .enumerate()
                .filter_map(|(i, v)| problem(v.state).then_some(i))
                .collect::<Vec<_>>(),
        );
        let issue_count = issues.len();
        let summary = gds::t_untracked!(
            "mail-migration-review-count",
            total = total,
            new = new,
            problems = issue_count
        );
        AnyView::new(
            view! {column(class="mail-migration-body mail-migration-review"){
                text(class="mail-migration-lead") {{summary}}
                text(class="mail-migration-hint") {{text("mail-migration-review-help")}}
                { (issue_count>0).then(||AnyView::new(view!{Button(class="mail-migration-filter",size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|{
                    self.page.set(0);self.problems_only.update(|v|*v = !*v);
                }) {{move||text(if self.problems_only.get(){"mail-migration-show-all"}else{"mail-migration-show-problems"})}}})) }
                column(class="mail-migration-list"){
                    {move||{
                        let start=self.page.get().saturating_mul(PAGE_SIZE);
                        if self.problems_only.get(){
                            issues.iter().skip(start).take(PAGE_SIZE).map(|&i|preview_row(&plan.rows[i])).collect::<Vec<_>>()
                        }else{
                            plan.rows.iter().skip(start).take(PAGE_SIZE).map(preview_row).collect::<Vec<_>>()
                        }
                    }}
                }
                {move||self.pager(if self.problems_only.get(){issue_count}else{total})}
                row(class="mail-migration-actions"){
                    Button(size=ButtonSize::Sm,disabled=Signal::stored_local(new==0),on:click=move |_|self.apply(mail)) {{text("mail-migration-apply")}}
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|self.edit()) {{text("mail-migration-edit")}}
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|self.close()) {{text("mail-close")}}
                }
            }},
        )
    }

    pub(super) fn result(self, mail: Mailbox) -> AnyView {
        let Some(report) = self.report.get_untracked() else {
            return AnyView::new(());
        };
        let failed = report.failures.len();
        let total = failed + report.skipped.len();
        let summary = gds::t_untracked!(
            "mail-migration-result-count",
            completed = report.completed,
            skipped = report.skipped.len(),
            failed = failed
        );
        let title = text(if report.cancelled {
            "mail-migration-stopped"
        } else {
            "mail-migration-done"
        });
        let resume = report.cancelled || failed > 0;
        let mail_source = directory(self.kind.get_untracked());
        AnyView::new(
            view! {column(class="mail-migration-body mail-migration-review"){
                text(class="mail-migration-lead") {{title}}
                text(class="mail-migration-value") {{summary}}
                column(class="mail-migration-list"){
                    {move||{
                        let start=self.page.get().saturating_mul(PAGE_SIZE);
                        (start..(start+PAGE_SIZE).min(total)).map(|i|if i<failed{report_row(&report.failures[i],true)}else{report_row(&report.skipped[i-failed],false)}).collect::<Vec<_>>()
                    }}
                }
                {self.pager(total)}
                row(class="mail-migration-actions"){
                    Button(size=ButtonSize::Sm,on:click=move |_|{
                        self.close();
                        if mail_source {mail.archive.show(mail);}else{mail.contacts.show(mail);}
                    }) {{text(if mail_source {"mail-migration-view-folders"}else{"mail-migration-view-contacts"})}}
                    {(resume).then(||AnyView::new(view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|self.preview(mail)) {{text("mail-migration-resume")}}}))}
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|self.edit()) {{text("mail-migration-another")}}
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|self.close()) {{text("mail-close")}}
                }
            }},
        )
    }
}
