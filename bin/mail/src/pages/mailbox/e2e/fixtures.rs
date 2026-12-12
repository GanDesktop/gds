//! Deterministic rich offline mailbox fixtures for Mail E2E testing.

use std::sync::Arc;

use anyhow::Result;
use uuid::Uuid;

use crate::{
    entities::{
        accounts::{Endpoint, Profile, Security, Settings, registry},
        contacts::Book,
        inbox::{Folder, SeedMessage, Store},
    },
    features::transport::Account,
    shared::data::{data_dir, database_path},
};

pub(super) struct SeededMailbox {
    pub(super) primary: Account,
}

fn imap_endpoint(host: &str, port: u16, user: &str) -> Endpoint {
    Endpoint {
        host: host.into(),
        port,
        security: Security::Tls,
        user: user.into(),
    }
}

fn make_profile(name: &str, from: &str, imap_host: &str, smtp_host: &str) -> Profile {
    Profile {
        id: Uuid::new_v4(),
        revision: 0,
        enabled: true,
        credential: Uuid::new_v4(),
        settings: Settings {
            name: name.into(),
            from: from.into(),
            jmap: None,
            ews: None,
            imap: imap_endpoint(imap_host, 993, from),
            smtp: imap_endpoint(smtp_host, 465, from),
            sent_mode: Some("server".into()),
            sent_folder: None,
            oauth: None,
            network: Default::default(),
        },
    }
}

fn split_header(raw: &[u8]) -> Vec<u8> {
    if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
        raw[..pos + 4].to_vec()
    } else if let Some(pos) = raw.windows(2).position(|w| w == b"\n\n") {
        raw[..pos + 2].to_vec()
    } else {
        raw.to_vec()
    }
}

fn seeded_html_newsletter() -> Vec<u8> {
    let raw = concat!(
        "From: Design Studio <design@gandesktop.org>\r\n",
        "To: Atlas Chen <atlas@gmail.com>\r\n",
        "Subject: =?UTF-8?B?UTQg5Lqn5ZOB6Lev57q/5Zu+5LiO55WM6Z2i6K+E5a6h?=\r\n",
        "Date: Fri, 11 Dec 2026 10:30:00 +0800\r\n",
        "Message-ID: <roadmap-2026@gandesktop.org>\r\n",
        "List-Unsubscribe: <https://lists.gandesktop.org/unsubscribe?token=eyJhbGciOiJIUzI1NiJ9.very-long-jwt-token-payload-1234567890>\r\n",
        "List-Unsubscribe-Post: List-Unsubscribe=One-Click\r\n",
        "MIME-Version: 1.0\r\n",
        "Content-Type: multipart/alternative; boundary=\"b-road\"\r\n",
        "\r\n",
        "--b-road\r\n",
        "Content-Type: text/plain; charset=utf-8\r\n",
        "\r\n",
        "Q4 产品路线图与界面评审要点：\r\n",
        "1. 顶栏与分栏线严格 44px 对齐\r\n",
        "2. 切换多选与筛选零跳变\r\n",
        "3. 完整自动化 E2E 回归框架\r\n",
        "\r\n",
        "--b-road\r\n",
        "Content-Type: text/html; charset=utf-8\r\n",
        "\r\n",
        "<!doctype html><html><body style=\"font-family:sans-serif;margin:0;padding:24px;background:#f8fafc;color:#0f172a;\">",
        "<div style=\"max-width:600px;margin:0 auto;background:#ffffff;border:1px solid #e2e8f0;border-radius:10px;padding:24px;\">",
        "<h1 style=\"margin:0 0 12px;font-size:20px;\">Q4 产品路线图与界面评审</h1>",
        "<p style=\"line-height:1.6;color:#334155;\">欢迎审阅本周 GDS Mail 客户端的视觉与交互优化清单。</p>",
        "<table style=\"width:100%;border-collapse:collapse;margin:16px 0;\">",
        "<tr><th style=\"text-align:left;padding:8px;border-bottom:1px solid #cbd5e1;\">模块</th><th style=\"text-align:left;padding:8px;border-bottom:1px solid #cbd5e1;\">状态</th></tr>",
        "<tr><td style=\"padding:8px;border-bottom:1px solid #e2e8f0;\">顶栏与分栏对齐</td><td style=\"padding:8px;border-bottom:1px solid #e2e8f0;\">已验证</td></tr>",
        "<tr><td style=\"padding:8px;\">外部图片开关</td><td style=\"padding:8px;\">默认开启</td></tr>",
        "</table>",
        "<p><a href=\"https://gandesktop.org/roadmap\" style=\"display:inline-block;padding:8px 16px;background:#2563eb;color:#fff;text-decoration:none;border-radius:6px;\">查看完整评审文档</a></p>",
        "<div style=\"margin-top:24px;padding:20px;background:#f1f5f9;border-radius:8px;\"><h2 style=\"margin:0 0 8px;font-size:16px;\">一、统一文档滚动与长邮件分页</h2><p style=\"line-height:1.7;color:#334155;\">信头、HTML 正文与附件卡片共享外层滚动视口，避免嵌套滚轮劫持与多余留白。长邮件按可视区域加预渲染缓冲分片光栅化，确保滚轮浏览流畅。</p></div>",
        "<div style=\"margin-top:20px;padding:20px;background:#ffffff;border:1px solid #e2e8f0;border-radius:8px;\"><h2 style=\"margin:0 0 8px;font-size:16px;\">二、阅读画布深浅色主题跟随</h2><p style=\"line-height:1.7;color:#334155;\">支持现代深色邮件自动应用暗色样式，并为声明固定白纸样式的传统邮件提供对比度保护，确保文字与链接清晰可读。</p></div>",
        "<div style=\"margin-top:20px;padding:20px;background:#eff6ff;border:1px solid #bfdbfe;border-radius:8px;\"><h2 style=\"margin:0 0 8px;font-size:16px;color:#1e3a8a;\">三、滚动裁剪完整性检查区域</h2><p style=\"line-height:1.7;color:#1e40af;\">当阅读区向下大幅滚动时，外部表面纹理必须严格遵守滚动容器顶边裁剪，不得覆盖顶部工具栏，同时底边新进入视口的内容应连续完整呈现。</p></div>",
        "<div style=\"margin-top:20px;padding:20px;background:#ffffff;border:1px solid #e2e8f0;border-radius:8px;\"><h2 style=\"margin:0 0 8px;font-size:16px;\">四、附件、日历与安全验证</h2><p style=\"line-height:1.7;color:#334155;\">包含 S/MIME、OpenPGP、SPF/DKIM 告警展示与本地归档预览，确保全部消息部件在统一布局下对齐。</p></div>",
        "<div style=\"margin-top:20px;padding:20px;background:#f8fafc;border:1px solid #cbd5e1;border-radius:8px;\"><h2 style=\"margin:0 0 8px;font-size:16px;\">五、性能与跨分辨率验证</h2><p style=\"line-height:1.7;color:#334155;\">在宽屏、紧凑与极窄窗口模式下保持交互控件无重叠、无裁切、无跳变，并在 1x 与 HiDPI 下保持文本清晰。</p></div>",
        "<div style=\"margin-top:20px;padding:20px;background:#ffffff;border:1px solid #e2e8f0;border-radius:8px;\"><h2 style=\"margin:0 0 8px;font-size:16px;\">六、发布检查清单</h2><p style=\"line-height:1.7;color:#334155;\">验证收件箱切换、多选批处理、页内查找、快捷撰写以及长邮件持续向下滚动后的画面稳定性。</p></div>",
        "</div></body></html>\r\n",
        "--b-road--\r\n",
    );
    raw.as_bytes().to_vec()
}

fn seeded_spoofing_alert() -> Vec<u8> {
    let raw = concat!(
        "From: \"Security Notice (trusted@bank.example)\" <alert@unverified-relay.example>\r\n",
        "Reply-To: collect@different-domain.example\r\n",
        "Sender: mailer@third-party.example\r\n",
        "To: Atlas Chen <atlas@gmail.com>\r\n",
        "Subject: =?UTF-8?B?6LSm5oi35a6J5YWo5o+Q6YaS77ya6K+356Gu6K6k55m75b2V5Zyw54K5?=\r\n",
        "Date: Fri, 11 Dec 2026 09:15:00 +0800\r\n",
        "Message-ID: <spoof-check-2026@unverified-relay.example>\r\n",
        "Authentication-Results: mx.gmail.com; spf=fail; dkim=fail\r\n",
        "MIME-Version: 1.0\r\n",
        "Content-Type: text/plain; charset=utf-8\r\n",
        "\r\n",
        "此邮件包含发件人显示名、Reply-To 与 Sender 不一致，用于验证安全告警徽章不会误显为绿色。\r\n",
    );
    raw.as_bytes().to_vec()
}

fn seeded_with_attachments() -> Vec<u8> {
    let raw = concat!(
        "From: Lin Wei <lin@gandesktop.org>\r\n",
        "To: Atlas Chen <atlas@gmail.com>\r\n",
        "Cc: Team <team@gandesktop.org>\r\n",
        "Subject: =?UTF-8?B?6K6+6K6h6KeE6IyD6ZmE5Lu25LiO5Zu+5qCH5qC35L6L?=\r\n",
        "Date: Thu, 10 Dec 2026 17:40:00 +0800\r\n",
        "Message-ID: <attachments-2026@gandesktop.org>\r\n",
        "MIME-Version: 1.0\r\n",
        "Content-Type: multipart/mixed; boundary=\"b-att\"\r\n",
        "\r\n",
        "--b-att\r\n",
        "Content-Type: text/plain; charset=utf-8\r\n",
        "\r\n",
        "请查收附件中的设计规格文档与示意图。\r\n",
        "\r\n",
        "--b-att\r\n",
        "Content-Type: text/plain; name=\"ui-spec.txt\"\r\n",
        "Content-Disposition: attachment; filename=\"ui-spec.txt\"\r\n",
        "\r\n",
        "GDS Mail Unified 44px Header & 24px Reader Rail Spec\r\n",
        "\r\n",
        "--b-att\r\n",
        "Content-Type: application/octet-stream; name=\"tokens-export.json\"\r\n",
        "Content-Disposition: attachment; filename=\"tokens-export.json\"\r\n",
        "\r\n",
        "{\"toolbar\":48,\"pane_header\":44,\"control\":32}\r\n",
        "--b-att--\r\n",
    );
    raw.as_bytes().to_vec()
}

fn seeded_calendar_invite() -> Vec<u8> {
    let raw = concat!(
        "From: Maya Zhou <maya@gandesktop.org>\r\n",
        "To: Atlas Chen <atlas@gmail.com>\r\n",
        "Subject: =?UTF-8?B?5ZGo5Lya6K6+6K6h5ZCM5q2l5Lya6K6u?=\r\n",
        "Date: Thu, 10 Dec 2026 14:20:00 +0800\r\n",
        "Message-ID: <invite-2026@gandesktop.org>\r\n",
        "MIME-Version: 1.0\r\n",
        "Content-Type: multipart/alternative; boundary=\"b-cal\"\r\n",
        "\r\n",
        "--b-cal\r\n",
        "Content-Type: text/plain; charset=utf-8\r\n",
        "\r\n",
        "下周一上午 10:00 同步 GDS Mail 设计走查结论。\r\n",
        "\r\n",
        "--b-cal\r\n",
        "Content-Type: text/calendar; charset=utf-8; method=REQUEST\r\n",
        "\r\n",
        "BEGIN:VCALENDAR\r\n",
        "VERSION:2.0\r\n",
        "PRODID:-//GDS//Mail E2E//EN\r\n",
        "METHOD:REQUEST\r\n",
        "BEGIN:VEVENT\r\n",
        "UID:gds-mail-e2e-sync-001\r\n",
        "DTSTAMP:20261211T080000Z\r\n",
        "DTSTART:20261214T020000Z\r\n",
        "DTEND:20261214T030000Z\r\n",
        "SUMMARY:GDS Mail 设计走查\r\n",
        "LOCATION:Studio A\r\n",
        "ORGANIZER:mailto:maya@gandesktop.org\r\n",
        "ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:atlas@gmail.com\r\n",
        "END:VEVENT\r\n",
        "END:VCALENDAR\r\n",
        "--b-cal--\r\n",
    );
    raw.as_bytes().to_vec()
}

fn seeded_plain_notes() -> Vec<u8> {
    let raw = concat!(
        "From: Kernel Team <kernel@gandesktop.org>\r\n",
        "To: Atlas Chen <atlas@gmail.com>\r\n",
        "Subject: =?UTF-8?B?57qv5paH5pys5oqA5pyv5aSH5b+Y77ya5p+l5om+5LiO5ruR5Yqo?=\r\n",
        "Date: Wed, 09 Dec 2026 11:05:00 +0800\r\n",
        "Message-ID: <plain-2026@gandesktop.org>\r\n",
        "MIME-Version: 1.0\r\n",
        "Content-Type: text/plain; charset=utf-8\r\n",
        "\r\n",
        "第一段：检查纯文本阅读模式在打开页内查找（Ctrl+F）时是否平滑稳定。\r\n\r\n",
        "第二段：关键词 ALIGNMENT 与 零跳变 验证中文与英文大小写不敏感高亮。\r\n\r\n",
        "第三段：长文本自然流动，不产生多余的嵌套滚动框。\r\n",
    );
    raw.as_bytes().to_vec()
}

fn seeded_headers_only() -> Vec<u8> {
    let raw = concat!(
        "From: Archive Bot <archive@gandesktop.org>\r\n",
        "To: Atlas Chen <atlas@gmail.com>\r\n",
        "Subject: =?UTF-8?B?5LuF57yT5a2Y5aS06YOo55qE5Y6G5Y+y6YKu5Lu2?=\r\n",
        "Date: Tue, 08 Dec 2026 08:00:00 +0800\r\n",
        "Message-ID: <headers-only-2026@gandesktop.org>\r\n",
        "MIME-Version: 1.0\r\n",
        "\r\n",
    );
    raw.as_bytes().to_vec()
}

fn seeded_secondary_work_mail() -> Vec<u8> {
    let raw = concat!(
        "From: Ops Desk <ops@fastmail.example>\r\n",
        "To: Atlas Work <atlas@fastmail.com>\r\n",
        "Subject: =?UTF-8?B?5Y+R5biD5rWB5rC057q/5Y+Y5pu06YCa55+l?=\r\n",
        "Date: Fri, 11 Dec 2026 11:00:00 +0800\r\n",
        "Message-ID: <work-ops-2026@fastmail.example>\r\n",
        "MIME-Version: 1.0\r\n",
        "Content-Type: text/plain; charset=utf-8\r\n",
        "\r\n",
        "Fastmail 工作账号的测试邮件，用于统一收件箱和多账号切换验证。\r\n",
    );
    raw.as_bytes().to_vec()
}

pub(super) fn seed() -> Result<SeededMailbox> {
    let mut profiles = registry()?;
    let mut google = make_profile(
        "Atlas Personal",
        "atlas@gmail.com",
        "imap.gmail.com",
        "smtp.gmail.com",
    );
    profiles.save(&google)?;
    google.revision += 1;
    profiles.select(google.id)?;

    let mut work = make_profile(
        "Atlas Work",
        "atlas@fastmail.com",
        "imap.fastmail.com",
        "smtp.fastmail.com",
    );
    profiles.save(&work)?;
    work.revision += 1;

    let google_key = google.storage_key(true);
    let work_key = work.storage_key(true);

    let mut store = Store::open(&database_path()?)?;
    store.replace_catalog(
        &google_key,
        &[
            Folder {
                name: "INBOX".into(),
                delimiter: Some("/".into()),
                selectable: true,
                subscribed: Some(true),
                flags: vec![],
                gmail_all_mail: false,
            },
            Folder {
                name: "Sent".into(),
                delimiter: Some("/".into()),
                selectable: true,
                subscribed: Some(true),
                flags: vec!["\\Sent".into()],
                gmail_all_mail: false,
            },
            Folder {
                name: "Archive".into(),
                delimiter: Some("/".into()),
                selectable: true,
                subscribed: Some(true),
                flags: vec!["\\Archive".into()],
                gmail_all_mail: false,
            },
            Folder {
                name: "Junk".into(),
                delimiter: Some("/".into()),
                selectable: true,
                subscribed: Some(true),
                flags: vec!["\\Junk".into()],
                gmail_all_mail: false,
            },
            Folder {
                name: "Trash".into(),
                delimiter: Some("/".into()),
                selectable: true,
                subscribed: Some(true),
                flags: vec!["\\Trash".into()],
                gmail_all_mail: false,
            },
            Folder {
                name: "Projects".into(),
                delimiter: Some("/".into()),
                selectable: false,
                subscribed: Some(true),
                flags: vec!["\\Noselect".into()],
                gmail_all_mail: false,
            },
            Folder {
                name: "Projects/GDS".into(),
                delimiter: Some("/".into()),
                selectable: true,
                subscribed: Some(true),
                flags: vec![],
                gmail_all_mail: false,
            },
        ],
    )?;

    let m6 = seeded_html_newsletter();
    let m5 = seeded_spoofing_alert();
    let m4 = seeded_with_attachments();
    let m3 = seeded_calendar_invite();
    let m2 = seeded_plain_notes();
    let m1_hdr = seeded_headers_only();

    store.seed_folder(
        &google_key,
        "INBOX",
        101,
        &[
            SeedMessage {
                uid: 106,
                header: split_header(&m6),
                raw: Some(m6),
                flags: vec![],
            },
            SeedMessage {
                uid: 105,
                header: split_header(&m5),
                raw: Some(m5),
                flags: vec!["\\Flagged".into()],
            },
            SeedMessage {
                uid: 104,
                header: split_header(&m4),
                raw: Some(m4),
                flags: vec!["\\Seen".into()],
            },
            SeedMessage {
                uid: 103,
                header: split_header(&m3),
                raw: Some(m3),
                flags: vec!["\\Seen".into()],
            },
            SeedMessage {
                uid: 102,
                header: split_header(&m2),
                raw: Some(m2),
                flags: vec!["\\Seen".into()],
            },
            SeedMessage {
                uid: 101,
                header: m1_hdr,
                raw: None,
                flags: vec!["\\Seen".into()],
            },
        ],
    )?;

    store.replace_catalog(
        &work_key,
        &[Folder {
            name: "INBOX".into(),
            delimiter: Some("/".into()),
            selectable: true,
            subscribed: Some(true),
            flags: vec![],
            gmail_all_mail: false,
        }],
    )?;
    let w1 = seeded_secondary_work_mail();
    store.seed_folder(
        &work_key,
        "INBOX",
        201,
        &[SeedMessage {
            uid: 201,
            header: split_header(&w1),
            raw: Some(w1),
            flags: vec![],
        }],
    )?;

    let mut book = Book::open(&data_dir()?)?;
    let _ = book.save_person(None, "Lin Wei", &["lin@gandesktop.org".into()]);
    let _ = book.save_person(None, "Maya Zhou", &["maya@gandesktop.org".into()]);
    let _ = book.save_person(
        None,
        "Design Studio",
        &[
            "design@gandesktop.org".into(),
            "studio@gandesktop.org".into(),
        ],
    );
    if let Ok(catalogue) = book.catalogue() {
        let member_ids: Vec<String> = catalogue
            .people
            .iter()
            .filter(|p| matches!(p.name.as_str(), "Design Studio" | "Lin Wei"))
            .filter_map(|p| p.addresses.first().map(|a| a.id.clone()))
            .collect();
        if !member_ids.is_empty() {
            let _ = book.save_group(None, "GDS Core", &member_ids);
        }
    }

    Ok(SeededMailbox {
        primary: Account::Saved(Arc::new(google)),
    })
}
