// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The HyperWM acceptance harness library.

//! The HyperWM acceptance harness.
//!
//! A *group* binary (`hyperwm-acceptance-group-<group>`) holds suites; its
//! `main` is [`group_main`]. The runner (`hyperwm-acceptance run`) starts
//! every group binary in a private environment (its own HOME, XDG
//! directories, runtime directory and session bus, lavapipe as the only
//! Vulkan driver) and collects the results. Inside a group every suite gets a
//! fresh compositor ([`Instance`]) on the headless backend; before each test
//! the instance is reset ([`Instance::reset`]).
//!
//! Tests are functions `fn(&mut Test) -> TestResult`. [`Test`] dereferences
//! to the [`Instance`] and records checks: the `check_*` macros log and mark
//! the test failed, the `require_*` macros also return `Err(Abort)`.
//!
//! Configuration is kept in Lua files in a private directory ([`Config`]); IPC goes
//! through hyperwm-ctl; test clients are separate processes ([`Client`]).

pub mod check;
pub mod client;
pub mod config;
pub mod env;
pub mod group;
pub mod instance;
pub mod log;
pub mod procs;
pub mod runner;
pub mod text;

use std::time::Duration;

pub use serde_json::Value as Json;

pub use check::Test;
pub use client::Client;
pub use config::Config;
pub use group::group_main;
pub use instance::{CommandOutput, CompositorKind, Instance, InstanceOptions};

/// The default timeout of one test.
pub const DEFAULT_TEST_TIMEOUT: Duration = Duration::from_secs(60);

/// A suite: tests that share one compositor instance, started with
/// `options()`.
pub struct Suite {
    /// The suite's name (`<group>:<suite>` selects it).
    pub name: &'static str,
    /// The options of the suite's instance.
    pub options: fn() -> InstanceOptions,
    /// The tests, run in order.
    pub tests: Vec<TestCase>,
}

/// What a test needs beyond a running compositor; a test whose need is not
/// met is skipped with the reason in the results.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    /// The probe compositor (`hyperwm-acceptance-compositor`) with its IPC
    /// request `probe` and test input devices.
    Probe,
    /// Headless outputs that render frames
    /// ([`Instance::render_available`]).
    Render,
    /// The compositor with the test shell embedded
    /// ([`CompositorKind::Shell`]).
    Shell,
}

/// A test ended early: the reason is already in the test log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Abort;

/// What a test returns; a test also fails when a check failed.
pub type TestResult = Result<(), Abort>;

/// One test.
pub struct TestCase {
    /// The test's name (`<group>:<suite>:<test>` selects it).
    pub name: &'static str,
    /// The test function.
    pub run: fn(&mut Test) -> TestResult,
    /// After this long the compositor is killed and the test is marked
    /// timed out (scaled by the runner's timeout scale).
    pub timeout: Duration,
    /// Skip the test with this reason.
    pub skip: Option<&'static str>,
    /// Skip the test unless these are available.
    pub needs: Vec<Need>,
    /// The test is expected to time out (the watchdog's own self-test): a
    /// timeout counts as a pass, anything else as a failure.
    pub expect_timeout: bool,
}

impl TestCase {
    /// A test with the default timeout (60 s), no skip reason and no needs.
    pub fn new(name: &'static str, run: fn(&mut Test) -> TestResult) -> TestCase {
        TestCase {
            name,
            run,
            timeout: DEFAULT_TEST_TIMEOUT,
            skip: None,
            needs: Vec::new(),
            expect_timeout: false,
        }
    }

    /// Skips the test with `reason`.
    pub fn skip(mut self, reason: &'static str) -> TestCase {
        self.skip = Some(reason);
        self
    }

    /// Sets the test's timeout.
    pub fn timeout(mut self, timeout: Duration) -> TestCase {
        self.timeout = timeout;
        self
    }

    /// Marks the test as expected to time out (for the harness's own
    /// watchdog test).
    pub fn expect_timeout(mut self) -> TestCase {
        self.expect_timeout = true;
        self
    }

    /// Adds a need.
    pub fn needs(mut self, need: Need) -> TestCase {
        if !self.needs.contains(&need) {
            self.needs.push(need);
        }
        self
    }
}
