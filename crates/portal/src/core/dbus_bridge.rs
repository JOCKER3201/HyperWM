// How D-Bus method calls reach the portal's thread.
//
// zbus runs its interfaces on its own executor thread; every method hands a
// job to the portal's thread through a hypertk-core channel and waits
// (without blocking zbus) for the job's reply. The portal's thread runs the
// jobs one after another, in arrival order, so a call still sees the state
// every earlier call left. A job may wait (ScreenCast.Start waits for its
// PipeWire node) while the loop keeps serving Wayland, PipeWire and timers;
// the next call starts once it is done.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use zbus::fdo;

/// One method call, run on the portal's thread.
pub struct Job(Box<dyn FnOnce() -> Pin<Box<dyn Future<Output = ()>>> + Send>);

impl Job {
    fn run(self) -> Pin<Box<dyn Future<Output = ()>>> {
        (self.0)()
    }
}

struct OneshotState<T> {
    value: Option<T>,
    waker: Option<Waker>,
    closed: bool,
}

/// The sending half of a reply.
struct ReplySender<T> {
    state: Arc<Mutex<OneshotState<T>>>,
}

impl<T> ReplySender<T> {
    fn send(self, value: T) {
        let waker = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.value = Some(value);
            state.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

impl<T> Drop for ReplySender<T> {
    fn drop(&mut self) {
        let waker = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.closed = true;
            state.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

/// The receiving half of a reply: `None` when the job was dropped unrun.
struct ReplyReceiver<T> {
    state: Arc<Mutex<OneshotState<T>>>,
}

impl<T> Future for ReplyReceiver<T> {
    type Output = Option<T>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<T>> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(value) = state.value.take() {
            return Poll::Ready(Some(value));
        }
        if state.closed {
            return Poll::Ready(None);
        }
        state.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

fn reply_channel<T>() -> (ReplySender<T>, ReplyReceiver<T>) {
    let state = Arc::new(Mutex::new(OneshotState {
        value: None,
        waker: None,
        closed: false,
    }));
    (
        ReplySender {
            state: state.clone(),
        },
        ReplyReceiver { state },
    )
}

/// The handle every D-Bus interface keeps: sends jobs to the portal's
/// thread. Cheap to clone, `Send + Sync`.
#[derive(Clone)]
pub struct Bridge {
    sender: hypertk_core::Sender<Job>,
}

impl Bridge {
    /// Wraps the sending end of the portal's job channel.
    pub fn new(sender: hypertk_core::Sender<Job>) -> Bridge {
        Bridge { sender }
    }

    /// Runs `call` on the portal's thread (after every earlier call) and
    /// returns its result.
    pub async fn call<T, E, F, Fut>(&self, call: F) -> Result<T, E>
    where
        T: Send + 'static,
        E: From<fdo::Error> + Send + 'static,
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, E>> + 'static,
    {
        let (tx, rx) = reply_channel();
        let job = Job(Box::new(move || {
            Box::pin(async move {
                let result = call().await;
                tx.send(result);
            })
        }));
        if self.sender.send(job).is_err() {
            return Err(fdo::Error::Failed("the portal is shutting down".into()).into());
        }
        rx.await
            .unwrap_or_else(|| Err(fdo::Error::Failed("the portal is shutting down".into()).into()))
    }
}

/// The portal thread's queue of jobs and its runner.
#[derive(Default)]
pub struct JobQueue {
    jobs: RefCell<VecDeque<Job>>,
    waker: RefCell<Option<Waker>>,
}

impl JobQueue {
    /// Queues a job (the channel's callback).
    pub fn push(&self, job: Job) {
        self.jobs.borrow_mut().push_back(job);
        let waker = self.waker.borrow_mut().take();
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    fn poll_next(&self, cx: &mut Context<'_>) -> Poll<Job> {
        let job = self.jobs.borrow_mut().pop_front();
        match job {
            Some(job) => Poll::Ready(job),
            None => {
                *self.waker.borrow_mut() = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }

    /// Runs the jobs forever, one at a time (a task on the portal's loop).
    pub async fn run(self: Rc<Self>) {
        loop {
            let job = std::future::poll_fn(|cx| self.poll_next(cx)).await;
            job.run().await;
        }
    }

    /// Drops the jobs that were not run (their callers get an error).
    pub fn clear(&self) {
        let jobs = std::mem::take(&mut *self.jobs.borrow_mut());
        drop(jobs);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dropped_reply_resolves_to_none() {
        let (tx, rx) = reply_channel::<u32>();
        drop(tx);
        let mut rx = std::pin::pin!(rx);
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        assert_eq!(rx.as_mut().poll(&mut cx), Poll::Ready(None));
    }

    #[test]
    fn a_sent_reply_resolves_to_its_value() {
        let (tx, rx) = reply_channel::<u32>();
        let mut rx = std::pin::pin!(rx);
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        assert_eq!(rx.as_mut().poll(&mut cx), Poll::Pending);
        tx.send(5);
        assert_eq!(rx.as_mut().poll(&mut cx), Poll::Ready(Some(5)));
    }
}
