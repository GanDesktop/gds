//! Off-thread blocking file inspection dispatch and PNG thumbnail encoding.

use std::sync::Arc;

use image::ImageEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use tokio_util::sync::CancellationToken;

use crate::service::file_inspection::{Error, Field, Metadata, Request, Source, Thumbnail};
use crate::service::task_manager::{self, Scope};

use super::State;

pub(super) enum MetadataOutcome {
    State(State<Metadata>),
    TransientFailure(Arc<str>),
}

pub(super) enum EncodedThumbnail {
    NotRequested,
    Available(Vec<u8>),
    Unavailable,
    TooLarge,
    Failed { message: Arc<str>, transient: bool },
}

pub(super) struct WorkerOutcome {
    pub(super) metadata: MetadataOutcome,
    pub(super) thumbnail: EncodedThumbnail,
}

pub(super) enum DispatchOutcome {
    Completed(WorkerOutcome),
    Cancelled,
    Unavailable(task_manager::Error),
}

pub(super) struct OutcomeFollowUp {
    pub(super) retry_metadata: bool,
    pub(super) retry_thumbnail: bool,
}

pub(super) async fn run_blocking_inspection(
    fonts: Arc<crate::service::fonts::SystemFonts>,
    scope: Option<Scope>,
    source: Source,
    request: Request,
    options: crate::service::file_inspection::Options,
    cancel: CancellationToken,
) -> DispatchOutcome {
    let Some(scope) = scope else {
        return DispatchOutcome::Unavailable(task_manager::Error::NoExecutor);
    };
    let worker_cancel = cancel.clone();
    match scope
        .spawn_blocking_named("File preview", move || {
            fonts.scope(|| inspect_off_thread(&source, request, options, &worker_cancel))
        })
        .await
    {
        Ok(outcome) => DispatchOutcome::Completed(outcome),
        Err(task_manager::Error::Closed(_)) => DispatchOutcome::Cancelled,
        Err(error) => {
            if cancel.is_cancelled() {
                DispatchOutcome::Cancelled
            } else {
                DispatchOutcome::Unavailable(error)
            }
        }
    }
}

fn is_transient_error(error: &Error) -> bool {
    matches!(error, Error::ExternalTimeout | Error::Io(_))
}

fn encode_thumbnail_png(thumbnail: &Thumbnail) -> Result<Vec<u8>, String> {
    let rgba = thumbnail.as_rgba();
    let mut encoded = Vec::new();
    let encoder =
        PngEncoder::new_with_quality(&mut encoded, CompressionType::Fast, FilterType::Sub);
    encoder
        .write_image(
            rgba.as_raw(),
            rgba.width(),
            rgba.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|err| err.to_string())?;
    Ok(encoded)
}

fn inspect_off_thread(
    source: &Source,
    request: Request,
    options: crate::service::file_inspection::Options,
    cancel: &CancellationToken,
) -> WorkerOutcome {
    let inspection = source.load_cancellable_with_options(request, options, cancel);
    let metadata = match inspection.metadata {
        Field::NotRequested => MetadataOutcome::State(State::NotRequested),
        Field::Available(meta) => MetadataOutcome::State(State::Ready(Arc::new(meta))),
        Field::Unavailable => MetadataOutcome::State(State::Unavailable),
        Field::Failed(Error::TooLarge) => MetadataOutcome::State(State::TooLarge),
        Field::Failed(err) if is_transient_error(&err) => {
            MetadataOutcome::TransientFailure(Arc::from(err.to_string()))
        }
        Field::Failed(err) => MetadataOutcome::State(State::Failed(Arc::from(err.to_string()))),
    };
    let thumbnail = match inspection.thumbnail {
        Field::NotRequested => EncodedThumbnail::NotRequested,
        Field::Available(thumb) => match encode_thumbnail_png(&thumb) {
            Ok(bytes) => EncodedThumbnail::Available(bytes),
            Err(err) => EncodedThumbnail::Failed {
                message: Arc::from(err),
                transient: false,
            },
        },
        Field::Unavailable => EncodedThumbnail::Unavailable,
        Field::Failed(Error::TooLarge) => EncodedThumbnail::TooLarge,
        Field::Failed(err) => EncodedThumbnail::Failed {
            transient: is_transient_error(&err),
            message: Arc::from(err.to_string()),
        },
    };
    WorkerOutcome {
        metadata,
        thumbnail,
    }
}
