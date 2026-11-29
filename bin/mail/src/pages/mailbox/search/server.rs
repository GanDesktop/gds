use super::*;

impl Search {
    pub(super) fn server_controls(self, mail: Mailbox) -> AnyView {
        AnyView::new(view! {
            column(class="mail-search-results") {
                row(class="mail-search-scopes") {
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,
                        on:click=move |_|{
                            self.server_limit.update(|limit|*limit=limit.is_none().then_some(search::server::DEFAULT_LIMIT));
                            self.run(mail,0,false);
                        }) {{move ||text(if self.server_limit.get().is_some() {"mail-search-cache-only"} else {"mail-search-server"})}}
                    {move || {
                        let limit=self.server_limit.get()?;
                        (self.snapshot.get().truncated>0 && limit < search::server::MAX_LIMIT).then(||AnyView::new(view!{
                            Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|{
                                self.server_limit.set(Some((limit*2).min(search::server::MAX_LIMIT)));self.run(mail,0,false);
                            }) {{text("mail-search-server-more")}}
                        }))
                    }}
                    text(class="mail-search-status") {{move || {
                        let snap=self.snapshot.get();
                        if self.server_limit.get().is_none(){text("mail-search-local-range")}
                        else if mail.offline.get(){text("mail-search-offline-range")}
                        else if self.busy.get(){text("mail-search-server-working")}
                        else if !snap.requested{text("mail-search-server-ready")}
                        else if snap.attachments_unsupported{text("mail-search-unsupported-files")}
                        else if snap.searched.is_empty() && snap.failures.is_empty(){text("mail-search-no-servers")}
                        else {gds::t!("mail-search-server-range",count=snap.searched.len() as i64)}
                    }}}
                }
                {move ||{
                    let snap=self.snapshot.get();
                    let mut details=vec![];
                    if !snap.failures.is_empty(){details.push(text("mail-search-server-error"));details.extend(snap.failures.iter().cloned());}
                    if snap.truncated>0 {details.push(gds::t!("mail-search-server-truncated",count=snap.truncated as i64));}
                    (!details.is_empty()).then(||view!{text(class="mail-search-status") {{details.join(" · ")}}})
                }}
            }
        })
    }
}
