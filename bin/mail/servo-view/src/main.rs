mod document_tools;
#[path = "../../src/shared/view_protocol.rs"]
mod view_protocol;

use std::{
    cell::Cell,
    collections::HashMap,
    error::Error,
    io::{self, BufRead, Write},
    rc::Rc,
    sync::mpsc,
    time::{Duration, Instant},
};

use dpi::PhysicalSize;
use euclid::Scale;
use image::{
    ExtendedColorType, ImageEncoder,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};
use servo::{
    Cursor, DeviceIntPoint, DeviceIntRect, DeviceIntSize, DevicePoint, DeviceVector2D,
    EventLoopWaker, InputEvent, JSValue, Key, KeyState, KeyboardEvent, Modifiers, MouseButton,
    MouseButtonAction, MouseButtonEvent, MouseMoveEvent, NavigationRequest, RenderingContext,
    Scroll, ServoBuilder, SoftwareRenderingContext, WebView, WebViewBuilder, WebViewDelegate,
};
use url::Url;
use view_protocol::{Command, Input, LINK_BASE, Output, PageEvent, Pointer};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

enum Event {
    Wake,
    Command(PageEvent<Command>),
    Closed,
}

#[derive(Clone)]
struct Waker(mpsc::Sender<Event>);

impl EventLoopWaker for Waker {
    fn wake(&self) {
        let _ = self.0.send(Event::Wake);
    }
    fn clone_box(&self) -> Box<dyn EventLoopWaker> {
        Box::new(self.clone())
    }
}

struct Delegate {
    page: u64,
    document: Url,
    dirty: Cell<bool>,
    tools: bool,
}

impl WebViewDelegate for Delegate {
    fn notify_new_frame_ready(&self, _: WebView) {
        self.dirty.set(true);
    }

    fn notify_cursor_changed(&self, _: WebView, cursor: Cursor) {
        let _ = emit(
            self.page,
            &Output::Cursor {
                pointer: cursor == Cursor::Pointer,
                text: cursor == Cursor::Text,
            },
            &[],
        );
    }

    fn notify_load_status_changed(&self, view: WebView, status: servo::LoadStatus) {
        if status == servo::LoadStatus::Complete {
            if self.tools {
                document_tools::install(self.page, &view);
            }
            tab_links(self.page, &view, 0);
        }
    }

    fn request_navigation(&self, _: WebView, request: NavigationRequest) {
        if request.url == self.document {
            request.allow();
            return;
        }
        let picture = request
            .url
            .as_str()
            .strip_prefix(LINK_BASE)
            .and_then(|p| p.strip_prefix("picture/"))
            .and_then(|p| p.parse().ok());
        let link = request
            .url
            .as_str()
            .strip_prefix(LINK_BASE)
            .and_then(|s| s.parse().ok());
        request.deny();
        if self.tools
            && let Some(index) = picture
        {
            let _ = emit(self.page, &Output::Picture { index }, &[]);
        }
        if let Some(index) = link {
            let _ = emit(self.page, &Output::Link { index }, &[]);
        }
    }
}

fn emit(page: u64, event: &Output, bytes: &[u8]) -> Result<()> {
    let mut out = io::stdout().lock();
    if page == 0 {
        // Single-document hosts pass a filename and expect untagged replies.
        serde_json::to_writer(&mut out, event)?;
    } else {
        serde_json::to_writer(&mut out, &PageEvent { page, event })?;
    }
    out.write_all(b"\n")?;
    out.write_all(bytes)?;
    out.flush()?;
    Ok(())
}

fn paint(page: u64, view: &WebView, context: &SoftwareRenderingContext) -> Result<()> {
    view.paint();
    let size = context.size();
    let rect = DeviceIntRect::from_origin_and_size(
        DeviceIntPoint::zero(),
        DeviceIntSize::new(size.width as i32, size.height as i32),
    );
    if let Some(image) = context.read_to_image(rect) {
        let mut png = Vec::new();
        PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::Sub)
            .write_image(
                image.as_raw(),
                size.width,
                size.height,
                ExtendedColorType::Rgba8,
            )?;
        emit(page, &Output::Frame { length: png.len() }, &png)?;
    }
    context.present();
    Ok(())
}

// Report the remaining focus stops to the native focus manager, so Tab can
// leave the document at either end. The script is supplied only by the host.
fn tab_links(page: u64, view: &WebView, step: i8) {
    let script = format!(
        r#"(() => {{
        const links = Array.from(document.querySelectorAll('a[href],img[data-gds-picture][tabindex]')).filter(a =>
            a.getClientRects().length && getComputedStyle(a).visibility === 'visible');
        let index = links.indexOf(document.activeElement);
        const step = {step};
        if (step) {{
            index = index < 0 && step < 0 ? links.length - 1 : index + step;
            if (links[index]) links[index].focus();
        }}
        return [index + 1 < links.length, index < 0 ? links.length > 0 : index > 0];
    }})()"#
    );
    view.evaluate_javascript(script, move |result| {
        if let Ok(JSValue::Array(values)) = result
            && let [JSValue::Boolean(next), JSValue::Boolean(previous)] = values.as_slice()
        {
            let _ = emit(
                page,
                &Output::TabLinks {
                    next: *next,
                    previous: *previous,
                },
                &[],
            );
        }
    });
}

fn set_zoom(view: &WebView, percent: u16) {
    let factor = f32::from(percent.clamp(50, 300)) / 100.;
    if (factor - view.page_zoom()).abs() > f32::EPSILON {
        view.set_page_zoom(factor);
    }
}

fn input(page: u64, view: &WebView, input: Input) {
    match input {
        Input::Resize {
            width,
            height,
            scale,
            zoom,
        } => {
            set_zoom(view, zoom);
            view.set_hidpi_scale_factor(Scale::new(scale));
            view.resize(PhysicalSize::new(width, height));
        }
        Input::Pointer { action, x, y } => {
            let point = DevicePoint::new(x, y).into();
            let event = match action {
                Pointer::Move => InputEvent::MouseMove(MouseMoveEvent::new(point)),
                Pointer::Down | Pointer::Up => {
                    let action = match action {
                        Pointer::Down => MouseButtonAction::Down,
                        _ => MouseButtonAction::Up,
                    };
                    InputEvent::MouseButton(MouseButtonEvent::new(
                        action,
                        MouseButton::Primary,
                        point,
                    ))
                }
            };
            view.notify_input_event(event);
        }
        Input::Scroll { dx, dy, x, y } => {
            view.notify_scroll_event(
                Scroll::Delta(DeviceVector2D::new(dx, dy).into()),
                DevicePoint::new(x, y).into(),
            );
        }
        Input::Key { key, shift } if key == "Tab" => {
            tab_links(page, view, if shift { -1 } else { 1 })
        }
        Input::Key { key, shift } => {
            let point = DevicePoint::new(1., 1.).into();
            let page = view.size().height * 0.9;
            let delta = match key.as_str() {
                "Home" => Some(Scroll::Start),
                "End" => Some(Scroll::End),
                "PageDown" | " " => Some(Scroll::Delta(
                    DeviceVector2D::new(0., if shift { -page } else { page }).into(),
                )),
                "PageUp" => Some(Scroll::Delta(DeviceVector2D::new(0., -page).into())),
                "ArrowDown" => Some(Scroll::Delta(DeviceVector2D::new(0., 40.).into())),
                "ArrowUp" => Some(Scroll::Delta(DeviceVector2D::new(0., -40.).into())),
                _ => None,
            };
            if let Some(delta) = delta {
                view.notify_scroll_event(delta, point);
            } else if let Ok(key) = key.parse::<Key>() {
                for state in [KeyState::Down, KeyState::Up] {
                    let mut event = KeyboardEvent::from_state_and_key(state, key.clone());
                    if shift {
                        event.event.modifiers = Modifiers::SHIFT;
                    }
                    view.notify_input_event(InputEvent::Keyboard(event));
                }
            }
        }
        Input::Find {
            revision,
            query,
            ordinal,
        } => document_tools::find(page, view, revision, query, ordinal),
        Input::Copy => {
            view.evaluate_javascript("window.getSelection().toString()", move |result| {
                if let Ok(JSValue::String(text)) = result
                    && !text.is_empty()
                {
                    let _ = emit(page, &Output::Selection { text }, &[]);
                }
            })
        }
        Input::SelectAll => view.evaluate_javascript(
            "window.getSelection().selectAllChildren(document.body)",
            |_| {},
        ),
    }
}

struct DocumentView {
    view: WebView,
    delegate: Rc<Delegate>,
    context: Rc<SoftwareRenderingContext>,
}

fn new_context(size: PhysicalSize<u32>) -> Result<Rc<SoftwareRenderingContext>> {
    SoftwareRenderingContext::new(size)
        .map(Rc::new)
        .map_err(|e| format!("Servo rendering context: {e:?}").into())
}

fn main() -> Result<()> {
    let legacy_path = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    let (tx, rx) = mpsc::channel();
    let waker = Waker(tx.clone());
    std::thread::spawn(move || {
        let mut initial_path = legacy_path.clone();
        for line in io::stdin().lock().lines().map_while(|line| line.ok()) {
            let command = if legacy_path.is_some() {
                let Ok(input) = serde_json::from_str::<Input>(&line) else {
                    break;
                };
                let event = match (input, &initial_path) {
                    (
                        Input::Resize {
                            width,
                            height,
                            scale,
                            zoom,
                        },
                        Some(path),
                    ) => {
                        let path = path.clone();
                        initial_path = None;
                        Command::Open {
                            path,
                            width,
                            height,
                            scale,
                            zoom,
                            document_tools: false,
                        }
                    }
                    (_, Some(_)) => continue,
                    (input, None) => Command::Input(input),
                };
                PageEvent { page: 0, event }
            } else {
                let Ok(command) = serde_json::from_str(&line) else {
                    break;
                };
                command
            };
            if tx.send(Event::Command(command)).is_err() {
                return;
            }
        }
        let _ = tx.send(Event::Closed);
    });
    let mut spare_context = Some(new_context(PhysicalSize::new(1, 1))?);
    let servo = ServoBuilder::default()
        .event_loop_waker(Box::new(waker))
        .build();
    let mut documents = HashMap::<u64, DocumentView>::new();
    let mut last_frame = Instant::now();
    loop {
        servo.spin_event_loop();
        let mut dirty = documents.values().any(|doc| doc.delegate.dirty.get());
        if dirty && last_frame.elapsed() >= Duration::from_millis(16) {
            for doc in documents.values() {
                if doc.delegate.dirty.replace(false) {
                    paint(doc.delegate.page, &doc.view, &doc.context)?;
                }
            }
            last_frame = Instant::now();
            dirty = false;
        }
        let first = if dirty {
            rx.recv_timeout(Duration::from_millis(16).saturating_sub(last_frame.elapsed()))
                .ok()
        } else {
            rx.recv().ok()
        };
        for event in first.into_iter().chain(rx.try_iter()).take(128) {
            let command = match event {
                Event::Wake => continue,
                Event::Closed => return Ok(()),
                Event::Command(command) => command,
            };
            match command.event {
                Command::Open {
                    path,
                    width,
                    height,
                    scale,
                    zoom,
                    document_tools,
                } => {
                    let document =
                        Url::from_file_path(path).map_err(|()| "document path must be absolute")?;
                    let delegate = Rc::new(Delegate {
                        page: command.page,
                        document: document.clone(),
                        dirty: Cell::new(false),
                        tools: document_tools,
                    });
                    let size = PhysicalSize::new(width, height);
                    let context = match spare_context.take() {
                        Some(context) => {
                            context.resize(size);
                            context
                        }
                        None => new_context(size)?,
                    };
                    let view = WebViewBuilder::new(&servo, context.clone())
                        .url(document)
                        .hidpi_scale_factor(Scale::new(scale))
                        .delegate(delegate.clone())
                        .build();
                    set_zoom(&view, zoom);
                    view.show();
                    view.set_focused(true);
                    documents.insert(
                        command.page,
                        DocumentView {
                            view,
                            delegate,
                            context,
                        },
                    );
                }
                Command::Input(event) => {
                    if let Some(doc) = documents.get(&command.page) {
                        if matches!(
                            event,
                            Input::Key { .. }
                                | Input::Pointer {
                                    action: Pointer::Down,
                                    ..
                                }
                        ) {
                            doc.view.set_focused(true);
                        }
                        input(command.page, &doc.view, event);
                    }
                }
                Command::Close => {
                    if let Some(doc) = documents.remove(&command.page)
                        && spare_context.is_none()
                    {
                        spare_context = Some(doc.context);
                    }
                }
            }
        }
    }
}
