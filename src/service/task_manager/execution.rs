//! Completion handles keep shutdown rejection distinct from executor failure.
use super::Closed;
use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll},
};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Closed(#[from] Closed),
    #[error("task scope has no I/O executor")]
    NoExecutor,
    #[error(transparent)]
    Join(#[from] tokio::task::JoinError),
}

enum State<T> {
    Running(tokio::task::JoinHandle<Result<T, Error>>),
    Rejected(Error),
    Done,
}

/// Dropping a [`Task`] detaches registered work without aborting cleanup.
pub struct Task<T> {
    state: State<T>,
}

impl<T> Task<T> {
    pub(super) fn running(task: tokio::task::JoinHandle<Result<T, Error>>) -> Self {
        Self {
            state: State::Running(task),
        }
    }

    pub(super) fn rejected(error: Error) -> Self {
        Self {
            state: State::Rejected(error),
        }
    }

    pub fn abort(&self) {
        if let State::Running(task) = &self.state {
            task.abort();
        }
    }
}

impl<T> Future for Task<T> {
    type Output = Result<T, Error>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        match &mut this.state {
            State::Running(task) => match Pin::new(task).poll(cx) {
                Poll::Pending => Poll::Pending,
                Poll::Ready(result) => {
                    this.state = State::Done;
                    Poll::Ready(result.map_err(Error::from).and_then(std::convert::identity))
                }
            },
            State::Rejected(_) => match std::mem::replace(&mut this.state, State::Done) {
                State::Rejected(error) => Poll::Ready(Err(error)),
                State::Running(_) | State::Done => {
                    unreachable!("state was just matched as Rejected")
                }
            },
            State::Done => panic!("completed task must not be polled again"),
        }
    }
}
