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
    let Some(Update::Frame(frame)) = output.blocking_recv() else {
        panic!("reader did not paint");
    };
    frame.image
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

#[test]
fn collapsed_table_single_side_border_does_not_paint_black_frame() {
    let html = r##"
        <body style="margin:0;background:white">
            <table width="300" cellspacing="0" cellpadding="0" style="border-collapse:collapse">
                <tr><td style="height:40px;border-bottom:2px solid #d0d7de"></td></tr>
                <tr><td style="height:40px"></td></tr>
            </table>
        </body>
    "##;
    let img = frame(html);
    // Top edge and left/right edges must stay pure white — never painted black by draw_table_borders.
    assert_eq!(img.get_pixel(150, 0).0, [255, 255, 255, 255]);
    assert_eq!(img.get_pixel(0, 20).0, [255, 255, 255, 255]);
    assert_eq!(img.get_pixel(299, 20).0, [255, 255, 255, 255]);
    // Bottom border of row 1 must paint the author's gray color (#d0d7de), not black.
    let gray_pixels = (35..46)
        .filter(|&y| img.get_pixel(150, y).0 == [0xd0, 0xd7, 0xde, 255])
        .count();
    assert!(gray_pixels >= 1, "expected author #d0d7de bottom divider");
    let black_pixels = (0..100)
        .flat_map(|y| (0..300).map(move |x| (x, y)))
        .filter(|&(x, y)| img.get_pixel(x, y).0[..3].iter().all(|&c| c < 80))
        .count();
    assert_eq!(
        black_pixels, 0,
        "collapsed table must not paint stray black border lines"
    );
}

#[test]
fn blocked_empty_alt_images_collapse_and_css_background_color_survives_blocked_url() {
    let html = r##"
        <body style="margin:0;background:white">
            <img src="https://blocked.example/hero.png" width="300" height="120" style="display:block;width:300px;height:120px" alt="">
            <div style="width:200px;height:40px;background:#1a73e8 url('https://blocked.example/bg.png') no-repeat"></div>
        </body>
    "##;
    let img = frame(html);
    // Because the blocked empty-alt image collapses to display:none, the blue box starts at y=0,
    // and keeps its #1a73e8 fallback color even though the remote background url() was removed.
    assert_eq!(img.get_pixel(50, 20).0, [0x1a, 0x73, 0xe8, 255]);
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
            crate::features::render::Options::default(),
            inputs,
            updates,
        ));
        send.send(Input::Resize {
            width: 180,
            height: 112,
            scale: 1.,
            zoom: 100,
            theme: CanvasTheme::LIGHT_PAPER,
            slice: None,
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
            assert_eq!(frame.image.get_pixel(90, 32).0, expected);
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
                Update::Frame(_) | Update::Cursor(_) => {}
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
                && frame.image.get_pixel(150, 100).0 == [0, 255, 0, 255]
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

#[tokio::test]
async fn remote_images_when_enabled_fetch_and_paint_into_document() {
    use gds::service::task_manager::Scope;
    use std::io::{Read, Write};
    use tokio::time::{Duration, timeout};

    let mut png = Vec::new();
    let solid = image::RgbaImage::from_pixel(32, 32, image::Rgba([220, 20, 40, 255]));
    solid
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();

    let server = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let addr = server.local_addr().unwrap();
    let body = png.clone();
    let http_server = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = server.accept() {
            let mut req = [0u8; 1024];
            let _ = stream.read(&mut req);
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(&body);
        }
    });

    let scope = Scope::with_handle(tokio::runtime::Handle::current(), false);
    let mail = format!(
        "Content-Type: text/html; charset=utf-8\r\n\r\n<body style='margin:0;background:white'><img src='http://{addr}/banner.png' width='32' height='32' alt='Banner'></body>"
    );
    let (send, inputs) = mpsc::unbounded_channel();
    let (updates, mut output) = mpsc::channel(8);
    let worker = tokio::spawn(crate::features::render::read(
        scope,
        Arc::from(mail.into_bytes()),
        crate::features::render::Options {
            remote_images: true,
            route: Some(crate::shared::network::Route::default()),
        },
        inputs,
        updates,
    ));
    send.send(Input::Resize {
        width: 120,
        height: 80,
        scale: 1.,
        zoom: 100,
        theme: CanvasTheme::LIGHT_PAPER,
        slice: None,
    })
    .unwrap();

    timeout(Duration::from_secs(15), async {
        loop {
            let Some(Update::Frame(frame)) = output.recv().await else {
                panic!("reader exited before painting fetched remote image");
            };
            if frame.image.get_pixel(16, 16).0 == [220, 20, 40, 255] {
                break;
            }
        }
    })
    .await
    .expect("remote image should download and paint");

    drop(send);
    worker.await.unwrap().unwrap();
    http_server.join().unwrap();
}

#[tokio::test]
async fn remote_images_honor_max_age_no_store_and_304_etag_revalidation() {
    use gds::service::task_manager::Scope;
    use std::{
        io::{Read, Write},
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
    };
    use tokio::time::{Duration, timeout};

    let png_bytes = |rgba: [u8; 4]| {
        let mut out = Vec::new();
        image::RgbaImage::from_pixel(32, 32, image::Rgba(rgba))
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    };
    let red_px = [220, 20, 40, 255];
    let green_px = [20, 200, 60, 255];
    let blue_px = [30, 80, 230, 255];
    let red_png = png_bytes(red_px);
    let green_png = png_bytes(green_px);
    let blue_png = png_bytes(blue_px);

    let hits_max_age = Arc::new(AtomicUsize::new(0));
    let hits_no_store = Arc::new(AtomicUsize::new(0));
    let hits_etag = Arc::new(AtomicUsize::new(0));
    let saw_if_none_match = Arc::new(AtomicUsize::new(0));
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));

    let server = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let addr = server.local_addr().unwrap();
    server.set_nonblocking(true).unwrap();

    let h_ma = Arc::clone(&hits_max_age);
    let h_ns = Arc::clone(&hits_no_store);
    let h_et = Arc::clone(&hits_etag);
    let h_inm = Arc::clone(&saw_if_none_match);
    let stop_srv = Arc::clone(&stop);
    let http_server = std::thread::spawn(move || {
        while !stop_srv.load(Ordering::Relaxed) {
            let Ok((mut stream, _)) = server.accept() else {
                std::thread::sleep(std::time::Duration::from_millis(5));
                continue;
            };
            let _ = stream.set_nonblocking(false);
            let mut req_buf = [0u8; 4096];
            let n = stream.read(&mut req_buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&req_buf[..n]);
            let path = req
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                .unwrap_or("");
            let has_inm = req.lines().any(|l| {
                l.to_ascii_lowercase().starts_with("if-none-match:") && l.contains("\"v1\"")
            });

            if path == "/max-age.png" {
                h_ma.fetch_add(1, Ordering::Relaxed);
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nCache-Control: public, max-age=3600\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    red_png.len()
                );
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.write_all(&red_png);
            } else if path == "/no-store.png" {
                let count = h_ns.fetch_add(1, Ordering::Relaxed) + 1;
                let body = if count == 1 { &red_png } else { &green_png };
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.write_all(body);
            } else if path == "/etag.png" {
                let count = h_et.fetch_add(1, Ordering::Relaxed) + 1;
                if count == 1 {
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nCache-Control: no-cache\r\nETag: \"v1\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        blue_png.len()
                    );
                    let _ = stream.write_all(header.as_bytes());
                    let _ = stream.write_all(&blue_png);
                } else {
                    if has_inm {
                        h_inm.fetch_add(1, Ordering::Relaxed);
                    }
                    let header = "HTTP/1.1 304 Not Modified\r\nCache-Control: max-age=3600\r\nETag: \"v1\"\r\nConnection: close\r\n\r\n";
                    let _ = stream.write_all(header.as_bytes());
                }
            }
        }
    });

    let render_expect_pixel = |path: &str, expected: [u8; 4]| {
        let mail = format!(
            "Content-Type: text/html; charset=utf-8\r\n\r\n<body style='margin:0;background:white'><img src='http://{addr}{path}' width='32' height='32'></body>"
        );
        async move {
            let scope = Scope::with_handle(tokio::runtime::Handle::current(), false);
            let (send, inputs) = mpsc::unbounded_channel();
            let (updates, mut output) = mpsc::channel(8);
            let worker = tokio::spawn(crate::features::render::read(
                scope,
                Arc::from(mail.into_bytes()),
                crate::features::render::Options {
                    remote_images: true,
                    route: Some(crate::shared::network::Route::default()),
                },
                inputs,
                updates,
            ));
            send.send(Input::Resize {
                width: 120,
                height: 80,
                scale: 1.,
                zoom: 100,
                theme: CanvasTheme::LIGHT_PAPER,
                slice: None,
            })
            .unwrap();
            timeout(Duration::from_secs(15), async {
                loop {
                    let Some(Update::Frame(frame)) = output.recv().await else {
                        panic!("reader exited before painting {expected:?}");
                    };
                    if frame.image.get_pixel(16, 16).0 == expected {
                        break;
                    }
                }
            })
            .await
            .expect("expected pixel from remote image");
            drop(send);
            worker.await.unwrap().unwrap();
        }
    };

    // 1. `max-age=3600`: 1st load fetches, 2nd load hits cache with zero extra requests.
    render_expect_pixel("/max-age.png", red_px).await;
    assert_eq!(hits_max_age.load(Ordering::Relaxed), 1);
    render_expect_pixel("/max-age.png", red_px).await;
    assert_eq!(
        hits_max_age.load(Ordering::Relaxed),
        1,
        "fresh max-age image must be served from cache without a network hit"
    );

    // 2. `no-store`: never cached, 2nd load re-fetches and paints updated green image.
    render_expect_pixel("/no-store.png", red_px).await;
    assert_eq!(hits_no_store.load(Ordering::Relaxed), 1);
    render_expect_pixel("/no-store.png", green_px).await;
    assert_eq!(
        hits_no_store.load(Ordering::Relaxed),
        2,
        "no-store image must not be reused from cache"
    );

    // 3. `no-cache` + `ETag`: 2nd load sends `If-None-Match` -> 304 promotes to `max-age=3600` -> 3rd load hits cache with zero requests.
    render_expect_pixel("/etag.png", blue_px).await;
    assert_eq!(hits_etag.load(Ordering::Relaxed), 1);
    render_expect_pixel("/etag.png", blue_px).await;
    assert_eq!(hits_etag.load(Ordering::Relaxed), 2);
    assert_eq!(
        saw_if_none_match.load(Ordering::Relaxed),
        1,
        "stale/no-cache entry must send If-None-Match validator"
    );
    render_expect_pixel("/etag.png", blue_px).await;
    assert_eq!(
        hits_etag.load(Ordering::Relaxed),
        2,
        "304 response with max-age=3600 must refresh cache lifetime for subsequent loads"
    );

    stop.store(true, Ordering::Relaxed);
    http_server.join().unwrap();
}

#[test]
fn cancelling_render_session_releases_blitz_worker_and_scope_shutdown() {
    let supervisor = gds::service::task_manager::Supervisor::new(false).unwrap();
    let scope = supervisor.scope();
    let raw: Arc<[u8]> = Arc::from(
        b"From: a@example.com\r\nSubject: Cancel\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>hello</p>"
            .as_slice(),
    );
    let (_send, inputs) = mpsc::unbounded_channel();
    let (updates_tx, mut updates_rx) = mpsc::channel(4);
    let _ = _send.send(Input::Resize {
        width: 320,
        height: 180,
        scale: 1.,
        zoom: 100,
        theme: CanvasTheme::LIGHT_PAPER,
        slice: None,
    });
    let session_scope = scope.clone();
    drop(scope.spawn_cancellable_named(
        "Read message body",
        crate::features::render::read(
            session_scope,
            raw,
            crate::features::render::Options::default(),
            inputs,
            updates_tx,
        ),
    ));
    let frame = supervisor
        .block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(5), updates_rx.recv()).await
        })
        .unwrap()
        .unwrap();
    assert!(matches!(frame, Some(Update::Frame(_))));

    // Simulate closing the application while the reader inputs channel is still alive:
    // cancelling and shutting down the supervisor must finish promptly without deadlocking.
    let done = supervisor.runtime_handle().block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(3), scope.shutdown()).await
    });
    assert!(
        done.is_ok(),
        "Blitz worker deadlocked during scope shutdown"
    );
}

#[test]
fn pointer_hover_and_scroll_update_cursor_without_repainting() {
    let html = concat!(
        r#"<body style="margin:0;padding:0;font:16px/24px sans-serif">"#,
        r#"<div style="height:40px"><a href="https://example.org/cta" style="display:block;width:200px;height:40px">Open</a></div>"#,
        r#"<p style="margin:0;height:40px;width:300px">Hello</p>"#,
        r#"<div style="height:40px"><a name="inert" style="display:block;width:200px;height:40px">Inert</a></div>"#,
        r#"<div style="height:40px;width:200px;cursor:not-allowed"></div>"#,
        r#"<div style="height:260px"></div>"#,
        r#"<div style="height:60px"><a href="https://example.org/bottom" style="display:block;width:300px;height:60px">Bottom</a></div>"#,
        r#"</body>"#,
    );
    let mail = format!("Content-Type: text/html; charset=utf-8\r\n\r\n{html}");
    let prepared = reader_document(mail.as_bytes()).unwrap();
    let (tx, rx) = mpsc::unbounded_channel();
    let worker_tx = tx.clone();
    let (updates_tx, mut updates_rx) = mpsc::channel(16);

    let worker = std::thread::spawn(move || {
        read_session(
            prepared,
            ViewportInit {
                width: 320,
                height: 200,
                scale: 1.,
                zoom: 100,
                theme: CanvasTheme::LIGHT_PAPER,
                slice: None,
            },
            None,
            rx,
            worker_tx,
            updates_tx,
        )
    });

    // Wait for initial paint.
    let first = updates_rx.blocking_recv().expect("initial frame");
    assert!(matches!(first, Update::Frame(_)));

    let send_move = |tx: &mpsc::UnboundedSender<Event>, x: f32, y: f32| {
        tx.send(Event::Input(Input::Pointer {
            action: Pointer::Move,
            x,
            y,
        }))
        .unwrap();
    };
    let expect_cursor = |rx: &mut mpsc::Receiver<Update>, expected: &str| match rx
        .blocking_recv()
        .expect("expected cursor update")
    {
        Update::Cursor(got) => assert_eq!(got, expected),
        Update::Frame(_) => panic!("hover move must not trigger a full CPU repaint"),
        Update::Link(url) => panic!("unexpected link {url}"),
        Update::Selection(sel) => panic!("unexpected selection {sel}"),
    };

    // 1. Hovering a real `<a href>` link switches to pointer cursor without repainting.
    send_move(&tx, 40., 20.);
    expect_cursor(&mut updates_rx, "pointer");

    // 2. Hovering blank right padding of `<p>Hello</p>` switches back to default.
    send_move(&tx, 260., 60.);
    expect_cursor(&mut updates_rx, "default");

    // 3. Moving onto the text glyphs inside the SAME `<p>` node switches to text cursor.
    send_move(&tx, 14., 52.);
    expect_cursor(&mut updates_rx, "text");

    // 4. Hovering a bare `<a>` with no `href` does not show a link pointer.
    send_move(&tx, 150., 100.);
    expect_cursor(&mut updates_rx, "default");

    // 5. Explicit author CSS `cursor: not-allowed` is preserved.
    send_move(&tx, 40., 140.);
    expect_cursor(&mut updates_rx, "not-allowed");

    // 6. Leaving the webview resets to default.
    tx.send(Event::Input(Input::PointerLeave)).unwrap();
    expect_cursor(&mut updates_rx, "default");

    // 7. Scrolling the bottom link under a stationary pointer updates the cursor to pointer.
    // Move onto the blank spacer (`y = 160..420`) first so the cursor stays default.
    send_move(&tx, 40., 175.);
    tx.send(Event::Input(Input::Scroll {
        dx: 0.,
        dy: 300.,
        x: 40.,
        y: 175.,
    }))
    .unwrap();
    let mut saw_pointer = false;
    for _ in 0..4 {
        match updates_rx.blocking_recv().expect("scroll update") {
            Update::Cursor("pointer") => {
                saw_pointer = true;
                break;
            }
            Update::Frame(_) | Update::Cursor(_) => {}
            Update::Link(_) | Update::Selection(_) => panic!("unexpected update"),
        }
    }
    assert!(
        saw_pointer,
        "scrolling a link under the pointer must switch cursor to pointer"
    );

    tx.send(Event::Shutdown).unwrap();
    worker.join().unwrap().unwrap();
}

#[test]
fn slice_mode_measures_short_and_full_height_documents_and_paints_scrolled_tiles() {
    // 1. Short document with `html, body { height: 100% }` must still measure its real content height.
    let short_html = concat!(
        "Content-Type: text/html; charset=utf-8\r\n\r\n",
        r#"<html style="height:100%"><body style="height:100%;margin:0;padding:0"><div style="height:140px;background:#1a73e8"></div></body></html>"#
    );
    let prepared = reader_document(short_html.as_bytes()).unwrap();
    let (tx, rx) = mpsc::unbounded_channel();
    let worker_tx = tx.clone();
    let (updates_tx, mut updates_rx) = mpsc::channel(4);
    let _ = tx.send(Event::Shutdown);
    read_session(
        prepared,
        ViewportInit {
            width: 400,
            height: 600,
            scale: 1.0,
            zoom: 100,
            theme: CanvasTheme::LIGHT_PAPER,
            slice: Some(PaintSlice {
                x: 0,
                y: 0,
                width: 400,
                height: 900,
            }),
        },
        None,
        rx,
        worker_tx,
        updates_tx,
    )
    .unwrap();
    let Some(Update::Frame(short_frame)) = updates_rx.blocking_recv() else {
        panic!("missing short frame");
    };
    assert_eq!(short_frame.content_height, 140.0);
    assert_eq!(short_frame.offset_y, 0);
    assert_eq!(short_frame.image.height(), 140);
    assert_eq!(
        short_frame.image.get_pixel(20, 70).0,
        [0x1a, 0x73, 0xe8, 255]
    );

    // 2. Tall document paints a bounded tile at the requested slice offset and hit-tests in document space.
    let tall_html = concat!(
        "Content-Type: text/html; charset=utf-8\r\n\r\n",
        r#"<body style="margin:0;padding:0"><div style="height:1800px;background:white"></div>"#,
        r#"<a href="https://example.org/deep" style="display:block;width:240px;height:80px;background:#00c800">Deep</a></body>"#
    );
    let prepared = reader_document(tall_html.as_bytes()).unwrap();
    let (tx, rx) = mpsc::unbounded_channel();
    let worker_tx = tx.clone();
    let (updates_tx, mut updates_rx) = mpsc::channel(16);
    let worker = std::thread::spawn(move || {
        read_session(
            prepared,
            ViewportInit {
                width: 320,
                height: 400,
                scale: 1.0,
                zoom: 100,
                theme: CanvasTheme::LIGHT_PAPER,
                slice: Some(PaintSlice {
                    x: 0,
                    y: 0,
                    width: 320,
                    height: 600,
                }),
            },
            None,
            rx,
            worker_tx,
            updates_tx,
        )
    });
    let Some(Update::Frame(top_frame)) = updates_rx.blocking_recv() else {
        panic!("missing top frame");
    };
    assert_eq!(top_frame.content_height, 1880.0);
    assert_eq!(top_frame.offset_y, 0);
    assert_eq!(top_frame.image.height(), 600);

    tx.send(Event::Input(Input::Slice(PaintSlice {
        x: 0,
        y: 1600,
        width: 320,
        height: 400,
    })))
    .unwrap();
    let Some(Update::Frame(bottom_frame)) = updates_rx.blocking_recv() else {
        panic!("missing scrolled tile frame");
    };
    assert_eq!(bottom_frame.offset_y, 1600);
    assert_eq!(bottom_frame.image.height(), 280);
    assert_eq!(
        bottom_frame.image.get_pixel(40, 240).0,
        [0x00, 0xc8, 0x00, 255],
        "deep link should paint at y=1840 (tile-local y=240)"
    );

    // Document-space pointer at y=1840 hits the deep link.
    tx.send(Event::Input(Input::Pointer {
        action: Pointer::Move,
        x: 40.0,
        y: 1840.0,
    }))
    .unwrap();
    assert!(matches!(
        updates_rx.blocking_recv(),
        Some(Update::Cursor("pointer"))
    ));

    // Zooming to 150% scales reported content height into host CSS pixels.
    tx.send(Event::Input(Input::Resize {
        width: 320,
        height: 400,
        scale: 1.0,
        zoom: 150,
        theme: CanvasTheme::LIGHT_PAPER,
        slice: Some(PaintSlice {
            x: 0,
            y: 0,
            width: 320,
            height: 600,
        }),
    }))
    .unwrap();
    loop {
        match updates_rx.blocking_recv().expect("zoomed frame") {
            Update::Frame(zoomed) => {
                assert_eq!(zoomed.content_height, 2820.0);
                break;
            }
            Update::Cursor(_) => {}
            Update::Link(_) | Update::Selection(_) => panic!("unexpected update"),
        }
    }

    tx.send(Event::Shutdown).unwrap();
    worker.join().unwrap().unwrap();
}

#[test]
fn l1_dark_theme_adapts_plain_unstyled_and_media_query_emails_while_guarding_legacy_contrast() {
    let dark = CanvasTheme {
        dark: true,
        background: [0x1c, 0x22, 0x1e],
        foreground: [0xe6, 0xeb, 0xe8],
        link: [0x8a, 0xb4, 0xf8],
    };
    let render_with = |content_type: &str, body: &str, theme: CanvasTheme| {
        let mail = format!("Content-Type: {content_type}; charset=utf-8\r\n\r\n{body}");
        let prepared = reader_document(mail.as_bytes()).unwrap();
        let (tx, rx) = mpsc::unbounded_channel();
        let worker_tx = tx.clone();
        let (updates_tx, mut updates_rx) = mpsc::channel(4);
        let _ = tx.send(Event::Shutdown);
        read_session(
            prepared,
            ViewportInit {
                width: 320,
                height: 160,
                scale: 1.0,
                zoom: 100,
                theme,
                slice: None,
            },
            None,
            rx,
            worker_tx,
            updates_tx,
        )
        .unwrap();
        let Some(Update::Frame(frame)) = updates_rx.blocking_recv() else {
            panic!("missing frame");
        };
        frame
    };

    // 1. Plain-text and unstyled HTML follow dark canvas + light ink.
    for (ct, body) in [
        ("text/plain", "深色主题纯文本测试"),
        ("text/html", "<p>深色主题无样式正文</p>"),
    ] {
        let frame = render_with(ct, body, dark);
        assert_eq!(frame.background, dark.background);
        assert_eq!(frame.image.get_pixel(310, 150).0, [0x1c, 0x22, 0x1e, 255]);
        assert!(
            frame
                .image
                .pixels()
                .filter(|p| p.0[..3].iter().all(|c| *c > 180))
                .count()
                > 20,
            "expected readable light ink on dark canvas for {ct}"
        );
    }

    // 2. Author `@media (prefers-color-scheme: dark)` switches live between Light and Dark
    //    and is never overridden by heuristics even with muted dark-theme secondary text.
    let adaptive = concat!(
        "Content-Type: text/html; charset=utf-8\r\n\r\n",
        "<style>body{margin:0;background:#ffffff;color:#111111}\
         .muted{color:#666666}\
         @media (prefers-color-scheme: dark){body{background:#121820;color:#f0f4f8}.muted{color:#6b7280}}</style>\
         <body><p>Adaptive</p><p class='muted'>Secondary footer</p></body>"
    );
    let prepared = reader_document(adaptive.as_bytes()).unwrap();
    let (tx, rx) = mpsc::unbounded_channel();
    let worker_tx = tx.clone();
    let (updates_tx, mut updates_rx) = mpsc::channel(8);
    let worker = std::thread::spawn(move || {
        read_session(
            prepared,
            ViewportInit {
                width: 240,
                height: 120,
                scale: 1.0,
                zoom: 100,
                theme: CanvasTheme::LIGHT_PAPER,
                slice: None,
            },
            None,
            rx,
            worker_tx,
            updates_tx,
        )
    });
    let Some(Update::Frame(light_frame)) = updates_rx.blocking_recv() else {
        panic!("missing light frame");
    };
    assert_eq!(
        light_frame.image.get_pixel(200, 100).0,
        [255, 255, 255, 255]
    );

    tx.send(Event::Input(Input::Resize {
        width: 240,
        height: 120,
        scale: 1.0,
        zoom: 100,
        theme: dark,
        slice: None,
    }))
    .unwrap();
    let Some(Update::Frame(dark_frame)) = updates_rx.blocking_recv() else {
        panic!("missing dark frame");
    };
    assert_eq!(
        dark_frame.image.get_pixel(200, 100).0,
        [0x12, 0x18, 0x20, 255]
    );
    tx.send(Event::Shutdown).unwrap();
    worker.join().unwrap().unwrap();

    // 3. Boilerplate `<meta name="color-scheme" content="light dark">` that still hardcodes a
    //    white background without setting dark ink safely falls back to light paper contrast.
    let boilerplate_meta = render_with(
        "text/html",
        "<head><meta name='color-scheme' content='light dark'></head>\
         <body style='margin:0;background:#ffffff'><p>Visible text</p></body>",
        dark,
    );
    assert_eq!(boilerplate_meta.background, [255, 255, 255]);
    assert!(
        boilerplate_meta
            .image
            .pixels()
            .filter(|p| p.0[..3].iter().all(|c| *c < 80))
            .count()
            > 20,
        "boilerplate color-scheme meta with white bg must retain dark ink"
    );

    // 4. Styled legacy HTML without dark-mode opt-in ALWAYS renders on full light paper
    //    (respecting sender intent — never forcing dark outer margins around light cards).
    let white_bg_only = render_with(
        "text/html",
        "<body style='margin:0;background:#ffffff'><p>Visible text</p></body>",
        dark,
    );
    assert_eq!(white_bg_only.background, [255, 255, 255]);
    assert!(
        white_bg_only
            .image
            .pixels()
            .filter(|p| p.0[..3].iter().all(|c| *c < 80))
            .count()
            > 20,
        "white-bg legacy email must retain dark ink"
    );

    let dark_text_only = render_with(
        "text/html",
        "<body style='margin:0'><p style='color:#222222'>Visible text</p></body>",
        dark,
    );
    assert_eq!(dark_text_only.background, [255, 255, 255]);
    assert_eq!(
        dark_text_only.image.get_pixel(310, 150).0,
        [255, 255, 255, 255],
        "dark-text-only legacy email must render on white paper"
    );

    let centered_card = render_with(
        "text/html",
        "<body style='margin:0'><div style='width:140px;margin:16px auto;padding:12px;background:#ffffff;color:#222222'>Card</div></body>",
        dark,
    );
    assert_eq!(centered_card.background, [255, 255, 255]);
    assert_eq!(centered_card.image.get_pixel(8, 8).0, [255, 255, 255, 255]);
    assert_eq!(
        centered_card.image.get_pixel(160, 24).0,
        [255, 255, 255, 255]
    );
}

#[test]
fn horizontal_slice_paints_right_edge_of_wide_email_at_full_scale() {
    let mail = concat!(
        "Content-Type: text/html; charset=utf-8\r\n\r\n",
        "<!doctype html><html><body style='margin:0;padding:0;background:#ffffff'>",
        "<table width='800' cellspacing='0' cellpadding='0' style='width:800px;border-collapse:collapse'>",
        "<tr>",
        "<td style='width:680px;height:120px;background:#eeeeee'>Left</td>",
        "<td style='width:120px;height:120px;background:#00c800'>Right</td>",
        "</tr></table></body></html>"
    );
    let prepared = reader_document(mail.as_bytes()).unwrap();
    let (tx, rx) = mpsc::unbounded_channel();
    let worker_tx = tx.clone();
    let (updates_tx, mut updates_rx) = mpsc::channel(8);
    let worker = std::thread::spawn(move || {
        read_session(
            prepared,
            ViewportInit {
                width: 400,
                height: 200,
                scale: 1.0,
                zoom: 100,
                theme: CanvasTheme::LIGHT_PAPER,
                slice: Some(PaintSlice {
                    x: 0,
                    y: 0,
                    width: 800,
                    height: 200,
                }),
            },
            None,
            rx,
            worker_tx,
            updates_tx,
        )
    });

    let Some(Update::Frame(full)) = updates_rx.blocking_recv() else {
        panic!("missing full wide frame");
    };
    assert_eq!(full.overflow_width, Some(800.0));
    assert_eq!(full.image.width(), 800);
    assert_eq!(full.image.get_pixel(740, 60).0, [0x00, 0xc8, 0x00, 255]);

    tx.send(Event::Input(Input::Slice(PaintSlice {
        x: 400,
        y: 0,
        width: 400,
        height: 200,
    })))
    .unwrap();
    let Some(Update::Frame(right_tile)) = updates_rx.blocking_recv() else {
        panic!("missing right tile frame");
    };
    assert_eq!(right_tile.offset_x, 400);
    assert_eq!(right_tile.image.width(), 400);
    assert_eq!(
        right_tile.image.get_pixel(340, 60).0,
        [0x00, 0xc8, 0x00, 255]
    );

    tx.send(Event::Shutdown).unwrap();
    worker.join().unwrap().unwrap();
}

#[test]
fn overflow_width_tracks_genuine_horizontal_overflow_and_resize_preserves_contrast_fallback() {
    let dark = CanvasTheme {
        dark: true,
        background: [0x1c, 0x22, 0x1e],
        foreground: [0xe6, 0xeb, 0xe8],
        link: [0x8a, 0xb4, 0xf8],
    };
    let mail = concat!(
        "Content-Type: text/html; charset=utf-8\r\n\r\n",
        "<!doctype html><html><body style='margin:0;background:#ffffff'>",
        "<table width='600' cellspacing='0' cellpadding='0' style='width:600px'>",
        "<tr><td style='padding:16px'>Legacy light paper</td></tr>",
        "</table></body></html>"
    );
    let prepared = reader_document(mail.as_bytes()).unwrap();
    let (tx, rx) = mpsc::unbounded_channel();
    let worker_tx = tx.clone();
    let (updates_tx, mut updates_rx) = mpsc::channel(8);
    let worker = std::thread::spawn(move || {
        read_session(
            prepared,
            ViewportInit {
                width: 901,
                height: 400,
                scale: 1.5,
                zoom: 100,
                theme: dark,
                slice: Some(PaintSlice {
                    x: 0,
                    y: 0,
                    width: 901,
                    height: 400,
                }),
            },
            None,
            rx,
            worker_tx,
            updates_tx,
        )
    });

    // At 901px / 1.5x = 600.67 CSS px, the 600px table fits without horizontal overflow.
    let Some(Update::Frame(wide)) = updates_rx.blocking_recv() else {
        panic!("missing wide frame");
    };
    assert_eq!(wide.overflow_width, None);
    assert!(
        wide.image
            .pixels()
            .filter(|p| p.0[..3].iter().all(|c| *c < 80))
            .count()
            > 20,
        "legacy white-bg email must fall back to dark ink on light paper"
    );

    // Resizing narrower to 750px / 1.5x = 500 CSS px reports explicit 600px overflow
    // and keeps the contrast-protected light paper theme instead of reverting to Dark.
    tx.send(Event::Input(Input::Resize {
        width: 750,
        height: 400,
        scale: 1.5,
        zoom: 100,
        theme: dark,
        slice: Some(PaintSlice {
            x: 0,
            y: 0,
            width: 750,
            height: 400,
        }),
    }))
    .unwrap();
    let Some(Update::Frame(narrow)) = updates_rx.blocking_recv() else {
        panic!("missing narrow frame");
    };
    assert_eq!(narrow.overflow_width, Some(600.0));
    assert_eq!(
        narrow
            .image
            .get_pixel(narrow.image.width() - 10, narrow.image.height() - 10)
            .0,
        [255, 255, 255, 255]
    );
    assert!(
        narrow
            .image
            .pixels()
            .filter(|p| p.0[..3].iter().all(|c| *c < 80))
            .count()
            > 20,
        "resize must preserve light-paper contrast fallback"
    );

    tx.send(Event::Shutdown).unwrap();
    worker.join().unwrap().unwrap();
}
