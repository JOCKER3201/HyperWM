// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Queued data and submitters are `Send` (`Box<dyn IDrmCommitThreadData>`,
// `Box<dyn IDrmCommitSubmitter>`, both with a `Send` supertrait); requests and
// results own their request as `Box<DrmCommitThreadRequest>` (`Up` is not
// `Send`).
// `enqueue` returns `Err(request)` when it cannot take the request; `create`
// takes an `Option` (null submitter).
// The submitter moves into the worker thread, its only caller, so `submit`
// takes `&mut self`.
// The queue state is one `QueueState` behind a `Mutex`; taking the next request
// takes and returns the guard.
// Time points are `SteadyTimePoint`; the `None` cases of the options stand for
// the minimum and maximum time points.
// The completion fd is an eventfd through rustix; a fatal error aborts with
// `std::process::abort()`.
// `IDrmCommitThreadData` is downcast through `Any` (trait upcasting).

//! The DRM commit thread: submits queued atomic commits at their target
//! time, off the main thread.

use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;

use hyperwm_utils::memory::{Object, Up, make_unique};
use rustix::event::{EventfdFlags, eventfd};
use rustix::io::Errno;

use crate::utils::shared::{SteadyTimePoint, steady_now};

/// `IDRMCommitThreadData`: what a queued request carries to the submitter.
pub trait IDrmCommitThreadData: Any + Send {}

impl dyn IDrmCommitThreadData {
    /// `dynamic_cast<const T*>(&data)`.
    pub fn downcast_ref<T: IDrmCommitThreadData>(&self) -> Option<&T> {
        (self as &dyn Any).downcast_ref::<T>()
    }
}

/// The DRM commit thread request.
pub struct DrmCommitThreadRequest {
    pub id: u64,
    pub owner_id: u64,
    pub queue_key: u64,
    pub submit_at: Option<SteadyTimePoint>,
    pub target_presentation: Option<SteadyTimePoint>,
    pub blocks_queue: bool,
    pub data: Option<Box<dyn IDrmCommitThreadData>>,
}

impl Default for DrmCommitThreadRequest {
    fn default() -> Self {
        Self {
            id: 0,
            owner_id: 0,
            queue_key: 0,
            submit_at: None,
            target_presentation: None,
            blocks_queue: true,
            data: None,
        }
    }
}

/// The result of the DRM commit submitter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmCommitSubmitterResult {
    pub submitted: bool,
    pub error: i32,
}

/// The DRM commit submitter interface.
pub trait IDrmCommitSubmitter: Send {
    /// Data must own everything used by submit() and must not reference mutable backend state.
    /// submit() must not wait on user-space synchronization and must eventually return.
    fn submit(
        &mut self,
        commit_id: u64,
        data: &dyn IDrmCommitThreadData,
    ) -> DrmCommitSubmitterResult;
}

/// The result status of the DRM commit thread.
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DrmCommitThreadResultStatus {
    Submitted = 0,
    #[default]
    Failed,
    Cancelled,
}

/// The result of the DRM commit thread.
pub struct DrmCommitThreadResult {
    pub request: Box<DrmCommitThreadRequest>,
    pub status: DrmCommitThreadResultStatus,
    pub error: i32,
    pub missed_target: bool,
    pub completed_at: SteadyTimePoint,
}

impl DrmCommitThreadResult {
    fn new(request: Box<DrmCommitThreadRequest>) -> Self {
        Self {
            request,
            status: DrmCommitThreadResultStatus::Failed,
            error: 0,
            missed_target: false,
            completed_at: SteadyTimePoint::ZERO,
        }
    }
}

/// The queued request of the DRM commit thread.
struct QueuedRequest {
    sequence: u64,
    request: Box<DrmCommitThreadRequest>,
}

/// The blocker of the DRM commit thread.
#[derive(Clone, Copy)]
struct Blocker {
    commit_id: u64,
    owner_id: u64,
}

/// The active request of the DRM commit thread.
#[derive(Clone, Copy)]
struct ActiveRequest {
    commit_id: u64,
    owner_id: u64,
    queue_key: u64,
}

/// The members guarded by the queue mutex.
#[derive(Default)]
struct QueueState {
    queue: Vec<QueuedRequest>,
    blocked_queues: HashMap<u64, Blocker>,
    paused_queues: HashMap<u64, usize>,
    cancelling_queues: HashSet<u64>,
    cancelled_owners: HashSet<u64>,
    active_request: Option<ActiveRequest>,
    last_commit_id: u64,
    last_sequence: u64,
    stopping: bool,
}

/// The members the worker thread shares with the owner.
struct Shared {
    completion_fd: Option<OwnedFd>,
    queue_mutex: Mutex<QueueState>,
    queue_condition: Condvar,
    result_mutex: Mutex<Vec<DrmCommitThreadResult>>,
}

/// Locks a mutex, ignoring poisoning (a panicking submitter must not wedge the owner).
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// The DRM commit thread.
pub struct DrmCommitThread {
    shared: Arc<Shared>,
    thread: Mutex<Option<JoinHandle<()>>>,
    stop_mutex: Mutex<()>,
}

impl DrmCommitThread {
    pub fn create(submitter: Option<Box<dyn IDrmCommitSubmitter>>) -> Up<DrmCommitThread> {
        let Some(submitter) = submitter else {
            return Up::null();
        };

        let thread = make_unique(DrmCommitThread::new());
        if thread.shared.completion_fd.is_none() {
            return Up::null();
        }

        let shared = thread.shared.clone();
        let handle = std::thread::Builder::new()
            .name("drm-commit".to_string())
            .spawn(move || DrmCommitThread::run(&shared, submitter));
        match handle {
            Ok(handle) => *lock(&thread.thread) = Some(handle),
            // std::thread's constructor throws on failure; a thread that cannot start is a failed create.
            Err(_) => return Up::null(),
        }
        thread
    }

    fn new() -> DrmCommitThread {
        DrmCommitThread {
            shared: Arc::new(Shared {
                completion_fd: eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK).ok(),
                queue_mutex: Mutex::new(QueueState::default()),
                queue_condition: Condvar::new(),
                result_mutex: Mutex::new(Vec::new()),
            }),
            thread: Mutex::new(None),
            stop_mutex: Mutex::new(()),
        }
    }

    pub fn enqueue(
        &self,
        mut request: Box<DrmCommitThreadRequest>,
    ) -> Result<u64, Box<DrmCommitThreadRequest>> {
        if request.data.is_none()
            || request.id != 0
            || request.owner_id == 0
            || request.queue_key == 0
        {
            return Err(request);
        }

        let commit_id;
        {
            let mut q = lock(&self.shared.queue_mutex);
            const MAX_QUEUED_REQUESTS: usize = 64;
            if q.stopping
                || q.cancelled_owners.contains(&request.owner_id)
                || q.queue.len() >= MAX_QUEUED_REQUESTS
            {
                return Err(request);
            }

            q.last_commit_id = q.last_commit_id.wrapping_add(1);
            if q.last_commit_id == 0 {
                q.last_commit_id += 1;
            }

            commit_id = q.last_commit_id;
            request.id = commit_id;

            q.last_sequence = q.last_sequence.wrapping_add(1);
            let sequence = q.last_sequence;
            q.queue.push(QueuedRequest { sequence, request });
        }

        self.shared.queue_condition.notify_one();
        Ok(commit_id)
    }

    pub fn cancel_owner(&self, owner_id: u64) -> usize {
        if owner_id == 0 {
            return 0;
        }

        {
            let mut q = lock(&self.shared.queue_mutex);
            q.cancelled_owners.insert(owner_id);
        }

        let requests = self.take_owner_requests(owner_id);

        let mut cancelled_queues = HashSet::new();
        for request in &requests {
            cancelled_queues.insert(request.queue_key);
        }

        {
            let q = lock(&self.shared.queue_mutex);
            let _q = self
                .shared
                .queue_condition
                .wait_while(q, |q| {
                    !(q.active_request.is_none()
                        || q.active_request.is_some_and(|a| {
                            a.owner_id != owner_id && !cancelled_queues.contains(&a.queue_key)
                        }))
                })
                .unwrap_or_else(|e| e.into_inner());
        }

        let count = requests.len();
        for request in requests {
            let mut result = DrmCommitThreadResult::new(request);
            result.status = DrmCommitThreadResultStatus::Cancelled;
            result.error = Errno::CANCELED.raw_os_error();
            result.completed_at = steady_now();
            self.append_result(result);
        }

        {
            let mut q = lock(&self.shared.queue_mutex);
            q.blocked_queues
                .retain(|_, blocker| blocker.owner_id != owner_id);
            for queue in &cancelled_queues {
                q.cancelling_queues.remove(queue);
            }
        }

        self.shared.queue_condition.notify_one();

        count
    }

    pub fn pause_queue(&self, queue_key: u64) -> bool {
        if queue_key == 0 {
            return false;
        }

        let mut q = lock(&self.shared.queue_mutex);
        *q.paused_queues.entry(queue_key).or_insert(0) += 1;
        let _q = self
            .shared
            .queue_condition
            .wait_while(q, |q| {
                !(q.active_request.is_none()
                    || q.active_request.is_some_and(|a| a.queue_key != queue_key))
            })
            .unwrap_or_else(|e| e.into_inner());
        true
    }

    pub fn resume_queue(&self, queue_key: u64) -> bool {
        if queue_key == 0 {
            return false;
        }

        {
            let mut q = lock(&self.shared.queue_mutex);
            let Some(pause) = q.paused_queues.get_mut(&queue_key) else {
                return false;
            };
            *pause -= 1;
            if *pause == 0 {
                q.paused_queues.remove(&queue_key);
            }
        }

        self.shared.queue_condition.notify_one();
        true
    }

    pub fn release_queue(&self, queue_key: u64, commit_id: u64) -> bool {
        if queue_key == 0 || commit_id == 0 {
            return false;
        }

        {
            let mut q = lock(&self.shared.queue_mutex);
            match q.blocked_queues.get(&queue_key) {
                Some(blocker) if blocker.commit_id == commit_id => {}
                _ => return false,
            }

            q.blocked_queues.remove(&queue_key);
        }

        self.shared.queue_condition.notify_one();
        true
    }

    fn stop(&self) {
        let _stop_lock = lock(&self.stop_mutex);

        let mut cancelled: Vec<Box<DrmCommitThreadRequest>> = Vec::new();

        {
            let mut q = lock(&self.shared.queue_mutex);
            if !q.stopping {
                q.stopping = true;
                cancelled.reserve(q.queue.len());
                for queued in std::mem::take(&mut q.queue) {
                    cancelled.push(queued.request);
                }
            }
        }

        self.shared.queue_condition.notify_one();
        let handle = lock(&self.thread).take();
        if let Some(handle) = handle {
            if handle.thread().id() == std::thread::current().id() {
                std::process::abort();
            }

            let _ = handle.join();
        }

        for request in cancelled {
            let mut result = DrmCommitThreadResult::new(request);
            result.status = DrmCommitThreadResultStatus::Cancelled;
            result.error = Errno::CANCELED.raw_os_error();
            result.completed_at = steady_now();
            self.append_result(result);
        }

        {
            let mut q = lock(&self.shared.queue_mutex);
            q.active_request = None;
            q.blocked_queues.clear();
        }
    }

    pub fn stop_and_drain(&self) -> Vec<DrmCommitThreadResult> {
        self.stop();
        self.drain_results()
    }

    pub fn completion_fd(&self) -> RawFd {
        self.shared
            .completion_fd
            .as_ref()
            .map_or(-1, |fd| fd.as_raw_fd())
    }

    pub fn drain_results(&self) -> Vec<DrmCommitThreadResult> {
        let mut results = lock(&self.shared.result_mutex);

        if let Some(fd) = self.shared.completion_fd.as_ref() {
            let mut signals = [0u8; 8];
            loop {
                match rustix::io::read(fd, &mut signals) {
                    Ok(8) => continue,
                    Err(Errno::INTR) => continue,
                    _ => break,
                }
            }
        }

        std::mem::take(&mut *results)
    }

    pub fn accepting(&self) -> bool {
        !lock(&self.shared.queue_mutex).stopping
    }

    pub fn queued(&self) -> usize {
        lock(&self.shared.queue_mutex).queue.len()
    }

    pub fn submitting(&self) -> bool {
        lock(&self.shared.queue_mutex).active_request.is_some()
    }

    fn run(shared: &Arc<Shared>, mut submitter: Box<dyn IDrmCommitSubmitter>) {
        loop {
            let request;
            {
                let q = lock(&shared.queue_mutex);
                let (_q, next) = DrmCommitThread::take_next_request(shared, q);
                request = next;
            }

            let Some(request) = request else {
                return;
            };

            let submit_result = match request.data.as_deref() {
                Some(data) => submitter.submit(request.id, data),
                None => DrmCommitSubmitterResult::default(),
            };
            let completed_at = steady_now();

            let submitted = submit_result.submitted;
            let status = if submit_result.submitted {
                DrmCommitThreadResultStatus::Submitted
            } else {
                DrmCommitThreadResultStatus::Failed
            };
            let error = if submit_result.submitted {
                0
            } else if submit_result.error > 0 {
                submit_result.error
            } else {
                Errno::IO.raw_os_error()
            };
            let missed_target = submit_result.submitted
                && request
                    .target_presentation
                    .is_some_and(|target| completed_at > target);
            let result = DrmCommitThreadResult {
                request,
                status,
                error,
                missed_target,
                completed_at,
            };
            Shared::append_result(shared, result);

            {
                let mut q = lock(&shared.queue_mutex);
                let active = q.active_request.expect("the submitted request is active");
                if !submitted {
                    if q.blocked_queues
                        .get(&active.queue_key)
                        .is_some_and(|blocker| blocker.commit_id == active.commit_id)
                    {
                        q.blocked_queues.remove(&active.queue_key);
                    }
                }

                q.active_request = None;
            }

            shared.queue_condition.notify_all();
        }
    }

    fn take_next_request<'a>(
        shared: &'a Shared,
        mut q: MutexGuard<'a, QueueState>,
    ) -> (
        MutexGuard<'a, QueueState>,
        Option<Box<DrmCommitThreadRequest>>,
    ) {
        loop {
            if q.stopping {
                return (q, None);
            }

            let now = steady_now();

            let mut seen_queues = HashSet::new();
            let mut candidate: Option<usize> = None;
            let mut candidate_deadline = SteadyTimePoint::MAX;
            let mut candidate_sequence = u64::MAX;
            let mut earliest_wake: Option<SteadyTimePoint> = None;

            for (i, queued) in q.queue.iter().enumerate() {
                let key = queued.request.queue_key;

                if !seen_queues.insert(key)
                    || q.blocked_queues.contains_key(&key)
                    || q.paused_queues.contains_key(&key)
                    || q.cancelling_queues.contains(&key)
                    || q.cancelled_owners.contains(&queued.request.owner_id)
                {
                    continue;
                }

                let submit_at = queued.request.submit_at.unwrap_or(SteadyTimePoint::ZERO);
                if submit_at > now {
                    if earliest_wake.is_none_or(|wake| submit_at < wake) {
                        earliest_wake = Some(submit_at);
                    }
                    continue;
                }

                let deadline = queued
                    .request
                    .target_presentation
                    .unwrap_or(SteadyTimePoint::MAX);
                if candidate.is_none()
                    || deadline < candidate_deadline
                    || (deadline == candidate_deadline && queued.sequence < candidate_sequence)
                {
                    candidate = Some(i);
                    candidate_deadline = deadline;
                    candidate_sequence = queued.sequence;
                }
            }

            let Some(candidate) = candidate else {
                q = match earliest_wake {
                    Some(wake) => {
                        let timeout = wake.saturating_sub(steady_now());
                        shared
                            .queue_condition
                            .wait_timeout(q, timeout)
                            .unwrap_or_else(|e| e.into_inner())
                            .0
                    }
                    None => shared
                        .queue_condition
                        .wait(q)
                        .unwrap_or_else(|e| e.into_inner()),
                };
                continue;
            };

            let request = q.queue.remove(candidate).request;
            q.active_request = Some(ActiveRequest {
                commit_id: request.id,
                owner_id: request.owner_id,
                queue_key: request.queue_key,
            });
            if request.blocks_queue {
                q.blocked_queues.insert(
                    request.queue_key,
                    Blocker {
                        commit_id: request.id,
                        owner_id: request.owner_id,
                    },
                );
            }
            return (q, Some(request));
        }
    }

    fn append_result(&self, result: DrmCommitThreadResult) {
        Shared::append_result(&self.shared, result);
    }

    // The requests stay boxed: they move on into results without being copied.
    #[allow(clippy::vec_box)]
    fn take_owner_requests(&self, owner_id: u64) -> Vec<Box<DrmCommitThreadRequest>> {
        let mut requests = Vec::new();

        {
            let mut q = lock(&self.shared.queue_mutex);
            let mut i = 0;
            while i < q.queue.len() {
                if q.queue[i].request.owner_id != owner_id {
                    i += 1;
                    continue;
                }

                let queued = q.queue.remove(i);
                q.cancelling_queues.insert(queued.request.queue_key);
                requests.push(queued.request);
            }
        }

        requests
    }
}

impl Shared {
    /// `append_result` (the worker thread calls it without the owner).
    fn append_result(shared: &Shared, result: DrmCommitThreadResult) {
        let mut results = lock(&shared.result_mutex);
        results.push(result);
        shared.signal_results();
    }

    fn signal_results(&self) {
        let Some(fd) = self.completion_fd.as_ref() else {
            return;
        };
        let signal = 1u64.to_ne_bytes();
        while let Err(Errno::INTR) = rustix::io::write(fd, &signal) {}
    }
}

impl Object for DrmCommitThread {
    fn destructor(&self) {
        self.stop();
    }
}
