use crate::entities::message::{self as html, Document, Message, Node};

#[test]
fn mailbox_row_preserves_quoted_sender_and_only_dates_known_messages() {
    let mail = Message::parse(b"From: \"Smith, Jane\" <jane@example.net>\r\nDate: Thu, 1 Jan 1970 00:00:00 +0000\r\n\r\nHello").unwrap();
    assert_eq!(mail.sender_label, "Smith, Jane");
    assert_eq!(mail.sender_address.as_deref(), Some("jane@example.net"));
    assert_eq!(mail.sent_at, Some(std::time::UNIX_EPOCH));
    let no_date = Message::parse(b"From: jane@example.net\r\n\r\nHello").unwrap();
    assert_eq!(no_date.sender_label, "jane@example.net");
    assert_eq!((no_date.sender_address, no_date.sent_at), (None, None));
}

#[test]
fn invoice_preserves_totals_and_selects_the_real_plain_alternative() {
    let m = Message::parse(include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/examples/mail-reader/assets/invoice.eml"
    )))
    .unwrap();
    let html = m.html.unwrap().plain();
    assert!(html.contains("订单合计\t¥178.00"));
    assert!(!html.contains("订单摘要预览"));
    assert!(m.text.contains("2 × ¥68.00"));
}

#[test]
fn ticket_resolves_related_start_and_only_registers_its_embedded_png() {
    let m = Message::parse(include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/examples/mail-reader/assets/ticket.eml"
    )))
    .unwrap();
    assert!(m.html.is_some());
    assert_eq!(m.images.len(), 1);
    assert!(m.images.contains_key("gate@mail.demo"));
    assert!(!m.has_plain_part);
}

#[test]
fn html_only_keeps_code_newlines_and_nested_quotes_in_text_mode() {
    let m = Message::parse(include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/examples/mail-reader/assets/review.eml"
    )))
    .unwrap();
    assert!(m.text.contains("SELECT subject\nFROM messages"));
    assert!(m.text.contains("\n  AND archived = 0"));
    assert!(m.text.contains("\n> > 最初的样本"));
    assert!(!m.has_plain_part);
}

#[test]
fn display_tree_drops_active_content_and_keeps_labels_for_disallowed_links() {
    let d = Document::parse(
        r#"<div><script>discard()</script><iframe>discarded</iframe><p hidden>hidden</p><a href="file:///tmp/test">visible</a> <a href="https://example.org/">safe</a></div>"#,
    );
    assert_eq!(d.plain(), "visible safe <https://example.org/>");
}

#[test]
fn grid_skips_cells_occupied_by_previous_rowspans() {
    let d = Document::parse(
        "<table><tr><th rowspan=2>A</th><td>B</td></tr><tr><td colspan=2>C</td></tr></table>",
    );
    fn cells(nodes: &[Node]) -> Option<&[html::Cell]> {
        nodes.iter().find_map(|n| match n {
            Node::Table { cells, .. } => Some(cells.as_slice()),
            Node::Group(_, _, ns) => cells(ns),
            _ => None,
        })
    }
    let last = cells(&d.0).unwrap().last().unwrap();
    assert_eq!((last.x, last.y, last.width), (1, 1, 2));
}

#[test]
fn reply_uses_the_declared_mailbox_and_falls_back_to_the_sender() {
    let redirected =
        Message::parse(b"From: sender@example.org\r\nReply-To: list@example.org\r\n\r\ntext")
            .unwrap();
    let direct = Message::parse(b"From: sender@example.org\r\n\r\ntext").unwrap();
    assert_eq!(redirected.reply_to, "list@example.org");
    assert_eq!(direct.reply_to, "sender@example.org");
}

fn test_renderer() -> crate::features::render::Renderer {
    crate::features::render::Renderer::new(gds::service::task_manager::Scope::with_handle(
        tokio::runtime::Handle::current(),
        false,
    ))
}

#[tokio::test]
#[ignore = "requires the offscreen renderer (set GDS_MAIL_SERVO_VIEW)"]
async fn read_scroll_and_follow_links_in_one_servo_view() {
    use crate::{
        features::render::Update,
        shared::view_protocol::{Input, Pointer},
    };
    use tokio::sync::mpsc;
    let raw = br#"Content-Type: text/html; charset=utf-8

<body style="margin:0"><div style="position:relative">
<a href="https://example.org/report" style="display:block;width:80px;height:40px;background:red">Link</a>
<span style="position:absolute;top:0;left:30px;width:20px;height:40px;background:black"> </span></div>
<div style="height:3600px">Middle</div>
<a href="mailto:reader@example.org" style="display:block;width:80px;height:40px;background:lime">End</a></body>"#;
    let (input, rx) = mpsc::unbounded_channel();
    let (tx, mut updates) = mpsc::channel(4);
    let renderer = tokio::spawn(async move { test_renderer().read(raw, false, rx, tx).await });
    input
        .send(Input::Resize {
            width: 360,
            height: 300,
            scale: 1.,
            zoom: 100,
        })
        .unwrap();
    let click = |x, y| {
        for action in [Pointer::Move, Pointer::Down, Pointer::Up] {
            input.send(Input::Pointer { action, x, y }).unwrap();
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(15), async {
        while let Some(update) = updates.recv().await {
            if let Update::Frame(img) = update
                && img.get_pixel(10, 35).0 == [255, 0, 0, 255]
            {
                assert_eq!(img.get_pixel(40, 35).0, [0, 0, 0, 255]);
                break;
            }
        }
        // The 80 CSS px red header reaches screen x=90 only at 125% zoom.
        for (zoom, expanded) in [(125, true), (100, false)] {
            input
                .send(Input::Resize {
                    width: 360,
                    height: 300,
                    scale: 1.,
                    zoom,
                })
                .unwrap();
            loop {
                if let Update::Frame(image) = updates.recv().await.unwrap()
                    && (image.get_pixel(90, 35).0 == [255, 0, 0, 255]) == expanded
                {
                    break;
                }
            }
        }
        click(40., 20.); // Occluding span must not activate the underlying link.
        click(10., 20.);
        while let Some(event) = updates.recv().await {
            if let Update::Link(url) = event {
                assert_eq!(url, "https://example.org/report");
                break;
            }
        }
        input
            .send(Input::Key {
                key: "End".into(),
                shift: false,
            })
            .unwrap();
        loop {
            match updates.recv().await.unwrap() {
                Update::Frame(image) if image.get_pixel(20, 295).0 == [0, 255, 0, 255] => break,
                Update::Link(_) => panic!("unexpected second navigation"),
                _ => (),
            }
        }
        click(20., 280.);
        loop {
            if let Update::Link(url) = updates.recv().await.unwrap() {
                assert_eq!(url, "mailto:reader@example.org");
                break;
            }
        }
        input.send(Input::SelectAll).unwrap();
        input.send(Input::Copy).unwrap();
        loop {
            if let Update::Selection(s) = updates.recv().await.unwrap() {
                assert!(s.contains("Middle") && s.ends_with("End"));
                break;
            }
        }
    })
    .await
    .expect("embedded document did not respond");
    drop(input);
    renderer.await.unwrap().unwrap();
}

#[tokio::test]
#[ignore = "requires the offscreen renderer (set GDS_MAIL_SERVO_VIEW)"]
async fn replacing_a_message_reuses_servo_and_routes_only_the_current_document() {
    use crate::{
        features::render::Update,
        shared::view_protocol::{Input, Pointer},
    };
    use tokio::sync::mpsc;

    let renderer = test_renderer();
    let mut pid = None;
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        for (color, pixel, url) in [
            ("red", [255, 0, 0, 255], "https://example.org/first"),
            ("blue", [0, 0, 255, 255], "https://example.org/second"),
            ("red", [255, 0, 0, 255], "https://example.org/first"),
        ] {
            let raw = format!("Content-Type: text/html; charset=utf-8\n\n<body style='margin:0'><a style='display:block;height:100px;background:{color}' href='{url}'>{color}</a></body>");
            let (input, rx) = mpsc::unbounded_channel();
            let (tx, mut updates) = mpsc::channel(1);
            let engine = renderer.clone();
            let task = tokio::spawn(async move { engine.read(raw.as_bytes(), false, rx, tx).await });
            input.send(Input::Resize {width: 320, height: 200, scale: 1., zoom: 100}).unwrap();
            loop {
                match updates.recv().await.unwrap() {
                    Update::Frame(image) => {
                        let paint = image.get_pixel(90, 50).0;
                        if paint == pixel { break }
                        assert!(!matches!(paint, [255,0,0,255] | [0,0,255,255]), "received the previous message's frame");
                    }
                    Update::Link(_) | Update::Selection(_) => panic!("unexpected previous message event"),
                    _ => (),
                }
            }
            for action in [Pointer::Move, Pointer::Down, Pointer::Up] {
                input.send(Input::Pointer {action, x: 90., y: 50.}).unwrap();
            }
            loop {
                if let Update::Link(actual) = updates.recv().await.unwrap() {
                    assert_eq!(actual, url);
                    break;
                }
            }
            input.send(Input::SelectAll).unwrap();
            input.send(Input::Copy).unwrap();
            drop(updates);
            drop(input);
            task.await.unwrap().unwrap();
            let current = renderer.pid().await.expect("missing Servo process");
            assert_eq!(*pid.get_or_insert(current), current);
        }
    }).await.expect("Servo failed to switch documents");
}

#[tokio::test]
#[ignore = "requires the offscreen renderer (set GDS_MAIL_SERVO_VIEW)"]
async fn application_owns_servo_before_during_and_after_overlapping_readers() {
    use crate::{
        features::render::{Renderer, Update},
        shared::view_protocol::Input,
    };
    use std::{path::PathBuf, time::Duration};
    use tokio::sync::mpsc;

    fn open(
        renderer: &Renderer,
        color: &str,
        width: u32,
    ) -> (
        mpsc::UnboundedSender<Input>,
        mpsc::Receiver<Update>,
        tokio::task::JoinHandle<anyhow::Result<()>>,
    ) {
        let renderer = renderer.clone();
        let (input, rx) = mpsc::unbounded_channel();
        let (tx, updates) = mpsc::channel(2);
        let raw = format!(
            "Content-Type: text/html; charset=utf-8\n\n<body style='margin:0;background:{color}'><p>{color}</p></body>"
        );
        let task = tokio::spawn(async move { renderer.read(raw.as_bytes(), false, rx, tx).await });
        input
            .send(Input::Resize {
                width,
                height: 160,
                scale: 1.,
                zoom: 100,
            })
            .unwrap();
        (input, updates, task)
    }

    async fn frame(updates: &mut mpsc::Receiver<Update>, width: u32, rgb: [u8; 4]) {
        loop {
            if let Update::Frame(image) = updates.recv().await.unwrap() {
                assert_eq!(image.dimensions(), (width, 160));
                let pixel = image.get_pixel(80, 90).0;
                if pixel == rgb {
                    break;
                }
                assert!(
                    !matches!(pixel, [255, 0, 0, 255] | [0, 0, 255, 255]),
                    "received the other document's frame"
                );
            }
        }
    }

    tokio::time::timeout(Duration::from_secs(30), async {
        let app = test_renderer();
        app.warm_up().await.unwrap();
        let pid = app.pid().await.unwrap();
        let process = PathBuf::from(format!("/proc/{pid}"));
        assert!(process.exists());
        let (first, mut one, task_one) = open(&app, "red", 320);
        let (second, mut two, task_two) = open(&app, "blue", 400);
        tokio::join!(
            frame(&mut one, 320, [255, 0, 0, 255]),
            frame(&mut two, 400, [0, 0, 255, 255])
        );
        drop(first);
        drop(one);
        task_one.await.unwrap().unwrap();
        second.send(Input::SelectAll).unwrap();
        second.send(Input::Copy).unwrap();
        loop {
            if let Update::Selection(text) = two.recv().await.unwrap() {
                assert_eq!(text.trim(), "blue");
                break;
            }
        }
        drop(second);
        drop(two);
        task_two.await.unwrap().unwrap();
        assert_eq!(app.pid().await, Some(pid));
        assert!(process.exists());
        let late_window = app.clone();
        app.shutdown().await.unwrap();
        assert!(!process.exists());
        assert!(late_window.warm_up().await.is_err());
        late_window.shutdown().await.unwrap();
    })
    .await
    .expect("Servo failed to serve independent readers or shut down");
}

#[test]
fn account_selection_before_and_after_headers_chooses_the_same_cli_operation() {
    use super::{Arguments, Operation};
    use clap::Parser;
    let id = uuid::Uuid::new_v4().to_string();
    for args in [
        ["gds-mail", "--account", &id, "headers"],
        ["gds-mail", "headers", "--account", &id],
    ] {
        let parsed = Arguments::try_parse_from(args).unwrap();
        assert_eq!(parsed.account.unwrap().to_string(), id);
        assert!(matches!(parsed.operation, Some(Operation::Headers { .. })));
        assert!(parsed.files.is_empty());
    }
}

#[tokio::test]
#[ignore = "requires the offscreen renderer (set GDS_MAIL_SERVO_VIEW)"]
async fn find_selects_visible_dom_ranges_and_opens_only_the_embedded_picture() {
    use crate::{features::render::Update, shared::view_protocol::Input};
    use tokio::sync::mpsc;
    let message = include_bytes!("../../tests/reader-find.eml");
    let (input, rx) = mpsc::unbounded_channel();
    let (tx, mut updates) = mpsc::channel(8);
    let renderer = tokio::spawn(async move { test_renderer().read(message, false, rx, tx).await });
    input
        .send(Input::Resize {
            width: 360,
            height: 300,
            scale: 1.,
            zoom: 100,
        })
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            if matches!(updates.recv().await.unwrap(), Update::ToolsReady) {
                break;
            }
        }
        for (revision, needle, ordinal, expected) in [
            (1, "预约", 0, (1, 3)),
            (2, "预约", 1, (2, 3)),
            (3, "预约", 3, (1, 3)),
            (4, "预约", -1, (3, 3)),
            (5, "[*.]", 0, (1, 1)),
            (6, "absent", 0, (0, 0)),
        ] {
            input
                .send(Input::Find {
                    revision,
                    query: needle.into(),
                    ordinal,
                })
                .unwrap();
            loop {
                if let Update::Found {
                    revision: id,
                    current,
                    total,
                } = updates.recv().await.unwrap()
                {
                    assert_eq!((id, current, total), (revision, expected.0, expected.1));
                    break;
                }
            }
            if expected.1 > 0 {
                input.send(Input::Copy).unwrap();
                loop {
                    if let Update::Selection(value) = updates.recv().await.unwrap() {
                        assert_eq!(value, needle);
                        break;
                    }
                }
            }
        }
        input
            .send(Input::Key {
                key: "Tab".into(),
                shift: false,
            })
            .unwrap();
        input
            .send(Input::Key {
                key: "Enter".into(),
                shift: false,
            })
            .unwrap();
        loop {
            if let Update::Picture(file) = updates.recv().await.unwrap() {
                assert_eq!(file.name, "Library stamp");
                assert_eq!(&file.bytes[..8], b"\x89PNG\r\n\x1a\n");
                break;
            }
        }
    })
    .await
    .expect("viewer did not locate the range or open the embedded image");
    drop(input);
    renderer.await.unwrap().unwrap();
}
