use super::*;
use crate::features::render::presentation::reader_document;

fn frame(html: &str) -> image::RgbaImage {
    mime_frame("text/html", html)
}

fn mime_frame(content_type: &str, text: &str) -> image::RgbaImage {
    let mail = format!("Content-Type: {content_type}; charset=utf-8\r\n\r\n{text}");
    let prepared = reader_document(mail.as_bytes()).unwrap();
    let (events, input) = mpsc::unbounded_channel();
    drop(events);
    let (updates, mut output) = mpsc::channel(1);
    read(prepared, 360, 180, 1., 100, input, updates).unwrap();
    let Some(Update::Frame(image)) = output.blocking_recv() else {
        panic!("reader did not paint");
    };
    image
}

#[test]
fn unstyled_html_and_plain_originals_have_opaque_light_paper_and_dark_text() {
    for image in [
        frame(r#"您的通知<br>お知らせ<br><a href="https://example.org/">Link</a>"#),
        mime_frame("text/plain", "您的通知\nお知らせ"),
    ] {
        assert!(image.pixels().all(|pixel| pixel[3] == 255));
        assert_eq!(image.get_pixel(350, 170).0, [255, 255, 255, 255]);
        assert!(
            image
                .pixels()
                .filter(|p| p.0[..3].iter().all(|c| *c < 80))
                .count()
                > 20,
            "the message needs visible ink on the light canvas"
        );
    }
}

#[test]
fn author_backgrounds_paint_above_the_reader_canvas() {
    for html in [
        r#"<html style="background:#173548"><body>HTML color</body></html>"#,
        r#"<body style="background:#173548">Body color</body>"#,
    ] {
        assert_eq!(frame(html).get_pixel(350, 170).0, [23, 53, 72, 255]);
    }
    let tint = frame(r#"<div style="background:rgba(0,0,255,0.5);height:80px"></div>"#);
    let [r, g, b, a] = tint.get_pixel(50, 50).0;
    assert_eq!((b, a), (255, 255));
    assert_eq!(r, g);
    assert!((126..=129).contains(&r), "blue overlay on white: {r}");
}

#[test]
fn digits_in_an_unavailable_font_stack_are_visible() {
    let template = |code| {
        format!(
            r#"<body style="margin:0"><p style="width:200px;margin:0;padding:28px 24px;background:#f3f3f3;color:#5d5d5d;font:24px/28px 'Unavailable Mail Font A','Unavailable Mail Font B'">{code}</p></body>"#
        )
    };
    let digits = frame(&template("482731"));
    let blank = frame(&template("&nbsp;"));
    let ink = image::imageops::crop_imm(&digits, 24, 28, 160, 28);
    let empty = image::imageops::crop_imm(&blank, 24, 28, 160, 28);
    assert!(
        ink.to_image()
            .pixels()
            .zip(empty.to_image().pixels())
            .filter(|(a, b)| a != b)
            .count()
            > 60,
        "digits must leave visible ink inside the code box"
    );
}

#[test]
fn collapsed_layout_tables_do_not_paint_a_grid() {
    let template = |cell_css| {
        format!(
            r#"<body style="margin:0;background:white"><table border="0" style="border-collapse:collapse"><tr><td style="width:180px;height:60px;{cell_css}"></td></tr></table></body>"#
        )
    };
    let implicit = frame(&template(""));
    let borderless = frame(&template("border:0"));
    let outlined = frame(&template("border-style: solid"));
    assert!(
        implicit == borderless,
        "an unstyled cell must have the same empty frame as a borderless one"
    );
    assert!(
        outlined != borderless,
        "the author's visible border must still paint"
    );
}

#[tokio::test]
async fn closing_one_reader_preserves_the_other_readers_links_and_scroll() {
    use gds::service::task_manager::Scope;
    use tokio::time::{Duration, timeout};

    let scope = Scope::with_handle(tokio::runtime::Handle::current(), false);
    let open = |link, color| {
        let message = format!(
            "Content-Type: text/html\r\n\r\n<body style='margin:0'>\
            <a href='{link}' style='display:block;background:{color};width:110px;height:40px'>Open</a>\
            <div style='height:500px'></div><div style='background:lime;height:64px'></div></body>"
        );
        let (send, inputs) = mpsc::unbounded_channel();
        let (updates, output) = mpsc::channel(8);
        let worker = tokio::spawn(crate::features::render::read(
            scope.clone(),
            Arc::from(message.into_bytes()),
            inputs,
            updates,
        ));
        send.send(Input::Resize {
            width: 180,
            height: 112,
            scale: 1.,
            zoom: 100,
        })
        .unwrap();
        (send, output, worker)
    };

    timeout(Duration::from_secs(20), async {
        let (first, mut first_updates, first_worker) = open("https://example.test/one", "red");
        let (second, mut second_updates, second_worker) = open("https://example.test/two", "blue");
        for (output, expected) in [
            (&mut first_updates, [255, 0, 0, 255]),
            (&mut second_updates, [0, 0, 255, 255]),
        ] {
            let Some(Update::Frame(frame)) = output.recv().await else {
                panic!("no initial frame");
            };
            assert_eq!(frame.get_pixel(90, 32).0, expected);
        }
        drop(first);
        first_worker.await.unwrap().unwrap();
        assert!(first_updates.recv().await.is_none());

        for action in [Pointer::Move, Pointer::Down, Pointer::Up] {
            second
                .send(Input::Pointer {
                    action,
                    x: 8.,
                    y: 8.,
                })
                .unwrap();
        }
        loop {
            match second_updates
                .recv()
                .await
                .expect("reader closed during link activation")
            {
                Update::Link(url) => {
                    assert_eq!(url, "https://example.test/two");
                    break;
                }
                Update::Frame(_) => {}
                Update::Selection(_) => panic!("unexpected selection"),
            }
        }
        second
            .send(Input::Key {
                key: "End".into(),
                shift: false,
            })
            .unwrap();
        loop {
            if let Update::Frame(frame) = second_updates.recv().await.unwrap()
                && frame.get_pixel(150, 100).0 == [0, 255, 0, 255]
            {
                break;
            }
        }
        drop(second);
        second_worker.await.unwrap().unwrap();
    })
    .await
    .expect("reader did not respond");
}

#[test]
fn local_reader_never_contacts_the_image_origin() {
    let origin = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    origin.set_nonblocking(true).unwrap();
    let url = format!("http://{}/image.png", origin.local_addr().unwrap());
    let html = format!(
        "<img src='{url}' alt='Mailbox receipt'><style>body{{background:url({url})}}</style>"
    );
    let message = format!("Content-Type: text/html\r\n\r\n{html}");
    let prepared = reader_document(message.as_bytes()).unwrap();
    assert!(prepared.html.contains("Mailbox receipt"));
    assert!(!prepared.html.contains(&url));
    let _ = frame(&html);
    assert_eq!(
        origin.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}
