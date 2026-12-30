// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The program's `main` is the test `main`; each expectation is an assertion.
// A wait with a timeout is a scoped thread reporting through a channel
// (`recv_timeout`).
// The fake submitter moves into the commit thread; the test keeps its state
// through an `Arc`.
// A refused `enqueue` hands the request back (`Err(request)`), which is the
// test's "request still owned" check.

use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use hyperwm_backend::backend::drm::commit_thread::{
    DrmCommitSubmitterResult, DrmCommitThread, DrmCommitThreadRequest, DrmCommitThreadResult,
    DrmCommitThreadResultStatus, IDrmCommitSubmitter, IDrmCommitThreadData,
};
use hyperwm_backend::utils::shared::steady_now;

const ECANCELED: i32 = rustix::io::Errno::CANCELED.raw_os_error();
const EINVAL: i32 = rustix::io::Errno::INVAL.raw_os_error();

struct TestCommitData {
    value: i32,
}

impl IDrmCommitThreadData for TestCommitData {}

#[derive(Default)]
struct FakeState {
    results: Vec<DrmCommitSubmitterResult>,
    submitted_ids: Vec<u64>,
    submitted_values: Vec<i32>,
    blocked: bool,
}

/// The state `FakeCommitSubmitter` shares with the test (`submitter_ptr`).
#[derive(Clone, Default)]
struct FakeSubmitterHandle {
    inner: Arc<(Mutex<FakeState>, Condvar)>,
}

impl FakeSubmitterHandle {
    fn add_result(&self, result: DrmCommitSubmitterResult) {
        self.inner.0.lock().unwrap().results.push(result);
    }

    fn wait_for_submissions(&self, count: usize, timeout: Duration) -> bool {
        let (mutex, condition) = &*self.inner;
        let guard = mutex.lock().unwrap();
        let (_guard, result) = condition
            .wait_timeout_while(guard, timeout, |s| s.submitted_ids.len() < count)
            .unwrap();
        !result.timed_out()
    }

    fn block(&self) {
        self.inner.0.lock().unwrap().blocked = true;
    }

    fn unblock(&self) {
        self.inner.0.lock().unwrap().blocked = false;
        self.inner.1.notify_all();
    }

    fn submitted_ids(&self) -> Vec<u64> {
        self.inner.0.lock().unwrap().submitted_ids.clone()
    }

    fn submitted_values(&self) -> Vec<i32> {
        self.inner.0.lock().unwrap().submitted_values.clone()
    }
}

/// The fake commit submitter.
struct FakeCommitSubmitter {
    handle: FakeSubmitterHandle,
}

impl IDrmCommitSubmitter for FakeCommitSubmitter {
    fn submit(
        &mut self,
        commit_id: u64,
        data: &dyn IDrmCommitThreadData,
    ) -> DrmCommitSubmitterResult {
        let (mutex, condition) = &*self.handle.inner;
        let mut state = mutex.lock().unwrap();

        let commit_data = data.downcast_ref::<TestCommitData>().expect("test data");

        state.submitted_ids.push(commit_id);
        state.submitted_values.push(commit_data.value);

        let mut result = DrmCommitSubmitterResult {
            submitted: true,
            error: 0,
        };
        if !state.results.is_empty() {
            result = state.results.remove(0);
        }

        condition.notify_all();
        let _state = condition.wait_while(state, |s| s.blocked).unwrap();
        result
    }
}

fn make_submitter() -> (Box<dyn IDrmCommitSubmitter>, FakeSubmitterHandle) {
    let handle = FakeSubmitterHandle::default();
    (
        Box::new(FakeCommitSubmitter {
            handle: handle.clone(),
        }),
        handle,
    )
}

fn make_request(owner_id: u64, queue_key: u64, value: i32) -> Box<DrmCommitThreadRequest> {
    Box::new(DrmCommitThreadRequest {
        owner_id,
        queue_key,
        data: Some(Box::new(TestCommitData { value })),
        ..Default::default()
    })
}

fn enqueue(thread: &DrmCommitThread, request: Box<DrmCommitThreadRequest>) -> u64 {
    thread.enqueue(request).unwrap_or(0)
}

fn wait_for_results(fd: i32) -> bool {
    // SAFETY: the commit thread keeps its completion fd open while it lives.
    let fd = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd) };
    let mut fds = [rustix::event::PollFd::new(
        &fd,
        rustix::event::PollFlags::IN,
    )];
    let timeout = rustix::time::Timespec {
        tv_sec: 2,
        tv_nsec: 0,
    };
    matches!(rustix::event::poll(&mut fds, Some(&timeout)), Ok(1))
        && fds[0].revents().contains(rustix::event::PollFlags::IN)
}

fn result_for(results: &[DrmCommitThreadResult], id: u64) -> Option<&DrmCommitThreadResult> {
    results.iter().find(|result| result.request.id == id)
}

const TWO_SECONDS: Duration = Duration::from_secs(2);
const TWENTY_MS: Duration = Duration::from_millis(20);

#[test]
fn main() {
    let (submitter, submitter_ptr) = make_submitter();
    let thread = DrmCommitThread::create(Some(submitter));

    assert!(thread.valid());

    assert!(thread.completion_fd() >= 0);
    assert!(thread.accepting());

    let first = enqueue(&thread, make_request(1, 10, 100));
    let second = enqueue(&thread, make_request(2, 10, 200));

    assert_ne!(first, 0);
    assert!(second > first);
    assert!(submitter_ptr.wait_for_submissions(1, TWO_SECONDS));
    assert!(wait_for_results(thread.completion_fd()));

    let results = thread.drain_results();
    assert_eq!(results.len(), 1);
    assert!(result_for(&results, first).is_some());
    assert_eq!(
        result_for(&results, first).unwrap().status,
        DrmCommitThreadResultStatus::Submitted
    );
    assert_eq!(thread.cancel_owner(2), 1);
    assert!(wait_for_results(thread.completion_fd()));
    let results = thread.drain_results();
    assert_eq!(results.len(), 1);
    assert!(result_for(&results, second).is_some());
    assert_eq!(
        result_for(&results, second).unwrap().status,
        DrmCommitThreadResultStatus::Cancelled
    );
    assert_eq!(result_for(&results, second).unwrap().error, ECANCELED);

    let independent = enqueue(&thread, make_request(3, 20, 300));
    assert_ne!(independent, 0);
    assert!(submitter_ptr.wait_for_submissions(2, TWO_SECONDS));
    assert!(wait_for_results(thread.completion_fd()));
    let results = thread.drain_results();
    assert!(result_for(&results, independent).is_some());

    let blocked = enqueue(&thread, make_request(4, 10, 400));
    assert_ne!(blocked, 0);
    assert_eq!(thread.cancel_owner(4), 1);
    assert!(wait_for_results(thread.completion_fd()));
    let results = thread.drain_results();
    assert!(result_for(&results, blocked).is_some());
    assert_eq!(
        result_for(&results, blocked).unwrap().status,
        DrmCommitThreadResultStatus::Cancelled
    );

    assert!(thread.release_queue(10, first));
    assert!(!thread.release_queue(10, first));
    let released = enqueue(&thread, make_request(5, 10, 500));
    assert_ne!(released, 0);
    assert!(submitter_ptr.wait_for_submissions(3, TWO_SECONDS));
    assert!(wait_for_results(thread.completion_fd()));
    let results = thread.drain_results();
    assert!(result_for(&results, released).is_some());

    submitter_ptr.add_result(DrmCommitSubmitterResult {
        submitted: false,
        error: EINVAL,
    });
    assert!(thread.release_queue(20, independent));
    let failing = enqueue(&thread, make_request(6, 20, 600));
    assert_ne!(failing, 0);
    assert!(submitter_ptr.wait_for_submissions(4, TWO_SECONDS));
    assert!(wait_for_results(thread.completion_fd()));
    let results = thread.drain_results();
    assert!(result_for(&results, failing).is_some());
    assert_eq!(
        result_for(&results, failing).unwrap().status,
        DrmCommitThreadResultStatus::Failed
    );
    assert_eq!(result_for(&results, failing).unwrap().error, EINVAL);

    let mut late = make_request(7, 30, 700);
    late.target_presentation = Some(steady_now() - Duration::from_millis(1));
    late.blocks_queue = false;
    let late = enqueue(&thread, late);
    assert_ne!(late, 0);
    assert!(submitter_ptr.wait_for_submissions(5, TWO_SECONDS));
    assert!(wait_for_results(thread.completion_fd()));
    let results = thread.drain_results();
    assert!(result_for(&results, late).is_some());
    assert!(result_for(&results, late).unwrap().missed_target);

    submitter_ptr.block();
    let mut active = make_request(9, 50, 900);
    active.blocks_queue = false;
    let active = enqueue(&thread, active);
    assert_ne!(active, 0);
    assert!(submitter_ptr.wait_for_submissions(6, TWO_SECONDS));

    let mut active_follower = make_request(9, 50, 901);
    active_follower.blocks_queue = false;
    let active_follower = enqueue(&thread, active_follower);
    assert_ne!(active_follower, 0);

    let shared: &DrmCommitThread = &thread;
    std::thread::scope(|s| {
        let (tx, rx) = channel();
        s.spawn(move || tx.send(shared.cancel_owner(9)).unwrap());
        assert_eq!(rx.recv_timeout(TWENTY_MS), Err(RecvTimeoutError::Timeout));
        submitter_ptr.unblock();
        let cancelled = rx.recv_timeout(TWO_SECONDS);
        assert!(cancelled.is_ok());
        assert_eq!(cancelled.unwrap(), 1);
    });
    assert!(wait_for_results(thread.completion_fd()));
    let results = thread.drain_results();
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].request.id, active);
    assert_eq!(results[1].request.id, active_follower);
    assert!(result_for(&results, active).is_some());
    assert_eq!(
        result_for(&results, active).unwrap().status,
        DrmCommitThreadResultStatus::Submitted
    );
    assert_eq!(
        result_for(&results, active_follower).unwrap().status,
        DrmCommitThreadResultStatus::Cancelled
    );

    let cancelled_owner = make_request(9, 50, 901);
    let refused = thread.enqueue(cancelled_owner);
    assert!(refused.is_err());
    assert!(refused.err().unwrap().data.is_some());

    let mut future = make_request(8, 40, 800);
    future.submit_at = Some(steady_now() + Duration::from_secs(3600));
    let future = enqueue(&thread, future);
    assert_ne!(future, 0);
    let results = thread.stop_and_drain();
    assert!(!thread.accepting());
    assert!(result_for(&results, future).is_some());
    assert_eq!(
        result_for(&results, future).unwrap().status,
        DrmCommitThreadResultStatus::Cancelled
    );

    let ids = submitter_ptr.submitted_ids();
    let values = submitter_ptr.submitted_values();
    assert_eq!(ids.len(), 6);
    assert_eq!(values.len(), 6);
    assert_eq!(values[0], 100);
    assert_eq!(values[1], 300);
    assert_eq!(values[2], 500);
    assert_eq!(values[3], 600);
    assert_eq!(values[4], 700);
    assert_eq!(values[5], 900);

    let rejected = make_request(10, 50, 1000);
    let refused = thread.enqueue(rejected);
    assert!(refused.is_err());
    assert!(refused.err().unwrap().data.is_some());

    let (deadline_submitter, deadline_submitter_ptr) = make_submitter();
    let deadline_thread = DrmCommitThread::create(Some(deadline_submitter));
    assert!(deadline_thread.valid());

    deadline_submitter_ptr.block();
    let mut gate = make_request(11, 60, 1100);
    gate.blocks_queue = false;
    assert_ne!(enqueue(&deadline_thread, gate), 0);
    assert!(deadline_submitter_ptr.wait_for_submissions(1, TWO_SECONDS));

    let mut later_deadline = make_request(12, 70, 1200);
    later_deadline.blocks_queue = false;
    later_deadline.target_presentation = Some(steady_now() + Duration::from_secs(2));
    let mut earlier_deadline = make_request(13, 80, 1300);
    earlier_deadline.blocks_queue = false;
    earlier_deadline.target_presentation = Some(steady_now() + Duration::from_secs(1));
    assert_ne!(enqueue(&deadline_thread, later_deadline), 0);
    assert_ne!(enqueue(&deadline_thread, earlier_deadline), 0);

    deadline_submitter_ptr.unblock();
    assert!(deadline_submitter_ptr.wait_for_submissions(3, TWO_SECONDS));
    let deadline_values = deadline_submitter_ptr.submitted_values();
    assert_eq!(deadline_values[0], 1100);
    assert_eq!(deadline_values[1], 1300);
    assert_eq!(deadline_values[2], 1200);
    assert!(wait_for_results(deadline_thread.completion_fd()));
    deadline_thread.drain_results();

    let mut sleeping = make_request(14, 90, 1400);
    sleeping.blocks_queue = false;
    sleeping.submit_at = Some(steady_now() + Duration::from_secs(3600));
    let sleeping = enqueue(&deadline_thread, sleeping);
    assert_ne!(sleeping, 0);
    assert!(!deadline_submitter_ptr.wait_for_submissions(4, TWENTY_MS));

    let mut wake = make_request(15, 100, 1500);
    wake.blocks_queue = false;
    assert_ne!(enqueue(&deadline_thread, wake), 0);
    assert!(deadline_submitter_ptr.wait_for_submissions(4, TWO_SECONDS));
    let deadline_values = deadline_submitter_ptr.submitted_values();
    assert_eq!(deadline_values[3], 1500);

    let deadline_results = deadline_thread.stop_and_drain();
    assert_eq!(
        result_for(&deadline_results, sleeping).unwrap().status,
        DrmCommitThreadResultStatus::Cancelled
    );

    let (stop_submitter, stop_submitter_ptr) = make_submitter();
    let stop_thread = DrmCommitThread::create(Some(stop_submitter));
    assert!(stop_thread.valid());

    stop_submitter_ptr.block();
    let mut active_stop = make_request(16, 110, 1600);
    active_stop.blocks_queue = false;
    let active_stop = enqueue(&stop_thread, active_stop);
    assert_ne!(active_stop, 0);
    assert!(stop_submitter_ptr.wait_for_submissions(1, TWO_SECONDS));

    let shared: &DrmCommitThread = &stop_thread;
    std::thread::scope(|s| {
        let (tx, rx) = channel();
        s.spawn(move || {
            let _ = tx.send(shared.stop_and_drain());
        });
        assert!(matches!(
            rx.recv_timeout(TWENTY_MS),
            Err(RecvTimeoutError::Timeout)
        ));
        stop_submitter_ptr.unblock();
        let stop_results = rx.recv_timeout(TWO_SECONDS);
        assert!(stop_results.is_ok());
        let stop_results = stop_results.unwrap();
        assert_eq!(
            result_for(&stop_results, active_stop).unwrap().status,
            DrmCommitThreadResultStatus::Submitted
        );
    });

    let (barrier_submitter, barrier_submitter_ptr) = make_submitter();
    let barrier_thread = DrmCommitThread::create(Some(barrier_submitter));
    assert!(barrier_thread.valid());

    assert!(!barrier_thread.pause_queue(0));
    assert!(!barrier_thread.resume_queue(0));
    assert!(barrier_thread.pause_queue(120));
    assert!(barrier_thread.pause_queue(120));

    let mut paused = make_request(17, 120, 1700);
    paused.blocks_queue = false;
    let paused = enqueue(&barrier_thread, paused);
    let mut unpaused = make_request(18, 130, 1800);
    unpaused.blocks_queue = false;
    let unpaused = enqueue(&barrier_thread, unpaused);
    assert_ne!(paused, 0);
    assert_ne!(unpaused, 0);
    assert!(barrier_submitter_ptr.wait_for_submissions(1, TWO_SECONDS));
    assert_eq!(barrier_submitter_ptr.submitted_ids()[0], unpaused);
    assert!(!barrier_submitter_ptr.wait_for_submissions(2, TWENTY_MS));

    assert!(barrier_thread.resume_queue(120));
    assert!(!barrier_submitter_ptr.wait_for_submissions(2, TWENTY_MS));
    assert!(barrier_thread.resume_queue(120));
    assert!(barrier_submitter_ptr.wait_for_submissions(2, TWO_SECONDS));
    assert_eq!(barrier_submitter_ptr.submitted_ids()[1], paused);
    assert!(!barrier_thread.resume_queue(120));

    barrier_submitter_ptr.block();
    let mut active_barrier = make_request(19, 140, 1900);
    active_barrier.blocks_queue = false;
    assert_ne!(enqueue(&barrier_thread, active_barrier), 0);
    assert!(barrier_submitter_ptr.wait_for_submissions(3, TWO_SECONDS));

    let shared: &DrmCommitThread = &barrier_thread;
    std::thread::scope(|s| {
        let (tx, rx) = channel();
        s.spawn(move || tx.send(shared.pause_queue(140)).unwrap());
        assert_eq!(rx.recv_timeout(TWENTY_MS), Err(RecvTimeoutError::Timeout));
        barrier_submitter_ptr.unblock();
        let pausing = rx.recv_timeout(TWO_SECONDS);
        assert!(pausing.is_ok());
        assert!(pausing.unwrap());
    });
    assert!(barrier_thread.resume_queue(140));
    barrier_thread.stop_and_drain();
}

// HyperWM tests beyond the commit thread tests: the refusals and counters of DrmCommitThread.

#[test]
fn create_needs_a_submitter() {
    assert!(!DrmCommitThread::create(None).valid());
}

#[test]
fn enqueue_refuses_malformed_requests() {
    let (submitter, _handle) = make_submitter();
    let thread = DrmCommitThread::create(Some(submitter));
    assert!(thread.valid());

    let mut no_data = make_request(1, 1, 1);
    no_data.data = None;
    assert!(thread.enqueue(no_data).is_err());
    let mut with_id = make_request(1, 1, 1);
    with_id.id = 5;
    assert_eq!(thread.enqueue(with_id).err().map(|r| r.id), Some(5));
    assert!(thread.enqueue(make_request(0, 1, 1)).is_err());
    assert!(thread.enqueue(make_request(1, 0, 1)).is_err());
    assert_eq!(thread.cancel_owner(0), 0);
    assert!(!thread.release_queue(0, 1));
    assert!(!thread.release_queue(1, 0));
    assert!(!thread.resume_queue(77), "never paused");
    assert!(!thread.submitting());
    assert_eq!(thread.queued(), 0);
}

#[test]
fn at_most_64_requests_wait() {
    let (submitter, handle) = make_submitter();
    let thread = DrmCommitThread::create(Some(submitter));

    // everything waits behind a paused queue
    assert!(thread.pause_queue(1));
    let mut ids = Vec::new();
    for i in 0..64 {
        let mut request = make_request(1, 1, i);
        request.blocks_queue = false;
        ids.push(
            thread
                .enqueue(request)
                .unwrap_or_else(|_| panic!("room in the queue")),
        );
    }
    assert_eq!(thread.queued(), 64);
    // commit ids count up from 1
    assert_eq!(ids, (1..=64).collect::<Vec<u64>>());
    let refused = thread.enqueue(make_request(1, 1, 64));
    assert!(refused.is_err());
    assert_eq!(refused.err().unwrap().id, 0, "a refused request keeps id 0");

    // requests of one queue go one at a time, in order
    assert!(thread.resume_queue(1));
    assert!(handle.wait_for_submissions(64, TWO_SECONDS));
    assert_eq!(handle.submitted_values(), (0..64).collect::<Vec<i32>>());
    assert_eq!(handle.submitted_ids(), ids);
    assert!(wait_for_results(thread.completion_fd()));
    let mut results = Vec::new();
    while results.len() < 64 {
        results.extend(thread.drain_results());
        if results.len() < 64 {
            assert!(wait_for_results(thread.completion_fd()));
        }
    }
    assert!(
        results
            .iter()
            .all(|r| r.status == DrmCommitThreadResultStatus::Submitted
                && r.error == 0
                && !r.missed_target)
    );
    assert!(
        results
            .windows(2)
            .all(|w| w[0].completed_at <= w[1].completed_at)
    );
}

#[test]
fn a_blocking_request_holds_its_queue_until_released() {
    let (submitter, handle) = make_submitter();
    let thread = DrmCommitThread::create(Some(submitter));

    let first = enqueue(&thread, make_request(1, 7, 1));
    let second = enqueue(&thread, make_request(1, 7, 2));
    let other = enqueue(&thread, make_request(2, 8, 3));
    assert!(handle.wait_for_submissions(2, TWO_SECONDS));
    // queue 7 waits for its page flip; queue 8 went ahead
    assert!(!handle.wait_for_submissions(3, TWENTY_MS));
    assert_eq!(handle.submitted_values(), vec![1, 3]);
    assert!(
        !thread.release_queue(7, second),
        "only the blocker releases"
    );
    assert!(thread.release_queue(7, first));
    assert!(handle.wait_for_submissions(3, TWO_SECONDS));
    assert_eq!(handle.submitted_ids(), vec![first, other, second]);

    // a failed submission does not block its queue
    assert!(thread.release_queue(8, other));
    handle.add_result(DrmCommitSubmitterResult {
        submitted: false,
        error: 0,
    });
    let failing = enqueue(&thread, make_request(3, 9, 4));
    let after = enqueue(&thread, make_request(3, 9, 5));
    assert!(handle.wait_for_submissions(5, TWO_SECONDS));
    let mut results = Vec::new();
    while results
        .iter()
        .filter(|r: &&DrmCommitThreadResult| r.request.id == failing || r.request.id == after)
        .count()
        < 2
    {
        assert!(wait_for_results(thread.completion_fd()));
        results.extend(thread.drain_results());
    }
    let failed = result_for(&results, failing).unwrap();
    assert_eq!(failed.status, DrmCommitThreadResultStatus::Failed);
    // an error-less failure is reported as EIO
    assert_eq!(failed.error, rustix::io::Errno::IO.raw_os_error());
    assert_eq!(
        result_for(&results, after).unwrap().status,
        DrmCommitThreadResultStatus::Submitted
    );
}
