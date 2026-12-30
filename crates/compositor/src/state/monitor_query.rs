// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.
//
// The builder methods take and return `Self` by value; the tracker reference is a borrow (`MonitorQuery<'a>`) and the string criteria are owned.

use hyperwm_backend::output::output::IOutput;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Sp, dynamic_pointer_cast};

use crate::desktop::desktop_types::MonitorSp;
use crate::helpers::math::direction::Direction;
use crate::output::i_monitor_queryable::IMonitorQueryable;
use crate::output::monitor::Monitor;
use crate::rassert;
use crate::shared_defs::MonitorId;
use crate::state::monitor_query_core::MonitorQueryCore;
use crate::state::monitor_state_tracker::IMonitorStateTracker;

/// A monitor query on a state tracker.
pub struct MonitorQuery<'a> {
    id: Option<MonitorId>,
    name: Option<String>,
    desc: Option<String>,
    str_: Option<String>,
    config_string: Option<String>,
    output: Option<Sp<dyn IOutput>>,
    relative_to: Option<MonitorSp>,
    dir: Option<Direction>,
    vec: Option<Vector2D>,
    include_disabled: bool,
    tracker: &'a dyn IMonitorStateTracker,
}

impl<'a> MonitorQuery<'a> {
    /// Creates a query on the tracker.
    pub fn new(t: &'a dyn IMonitorStateTracker) -> MonitorQuery<'a> {
        MonitorQuery {
            id: None,
            name: None,
            desc: None,
            str_: None,
            config_string: None,
            output: None,
            relative_to: None,
            dir: None,
            vec: None,
            include_disabled: false,
            tracker: t,
        }
    }

    /// Queries by monitor id.
    pub fn id(mut self, id: MonitorId) -> Self {
        self.id = Some(id);
        self
    }

    /// Queries by name.
    pub fn name(mut self, name: &str) -> Self {
        self.name = Some(name.to_string());
        self
    }

    /// Queries by description.
    pub fn description(mut self, desc: &str) -> Self {
        self.desc = Some(desc.to_string());
        self
    }

    /// Queries by selector.
    pub fn selector(mut self, str_: &str) -> Self {
        self.str_ = Some(str_.to_string());
        self
    }

    /// Queries by config string.
    pub fn config_string(mut self, str_: &str) -> Self {
        self.config_string = Some(str_.to_string());
        self
    }

    /// Queries by position.
    pub fn vec(mut self, vec: Vector2D) -> Self {
        self.vec = Some(vec);
        self
    }

    /// Queries by output.
    pub fn output(mut self, output: Sp<dyn IOutput>) -> Self {
        self.output = Some(output);
        self
    }

    /// Queries relative to a monitor.
    pub fn relative_to(mut self, reference: MonitorSp) -> Self {
        self.relative_to = Some(reference);
        self
    }

    /// Queries in a direction.
    pub fn in_direction(mut self, dir: Direction) -> Self {
        self.dir = Some(dir);
        self
    }

    /// Whether to include disabled monitors.
    pub fn include_disabled(mut self, inc: bool) -> Self {
        self.include_disabled = inc;
        self
    }

    /// Runs the query.
    pub fn run(self) -> MonitorSp {
        let mons = self.mons();
        let mut queryable_monitors: Vec<Sp<dyn IMonitorQueryable>> = Vec::with_capacity(mons.len());
        for m in &mons {
            let queryable = dynamic_pointer_cast::<dyn IMonitorQueryable, _>(m);
            rassert!(
                queryable.valid(),
                "Monitor does not implement IMonitorQueryable"
            );
            queryable_monitors.push(queryable);
        }

        let mut core = MonitorQueryCore::new(&queryable_monitors);

        if let Some(id) = self.id {
            core = core.id(id);
        }
        if let Some(name) = &self.name {
            core = core.name(name);
        }
        if let Some(desc) = &self.desc {
            core = core.description(desc);
        }
        if let Some(str_) = &self.str_ {
            core = core.selector(str_);
        }
        if let Some(config_string) = &self.config_string {
            core = core.config_string(config_string);
        }
        if let Some(vec) = self.vec {
            core = core.vec(vec);
        }
        if let Some(output) = &self.output {
            core = core.output(output.clone());
        }
        if let Some(relative_to) = &self.relative_to {
            let mut relative: Sp<dyn IMonitorQueryable> = Sp::null();
            if relative_to.valid() {
                relative = dynamic_pointer_cast::<dyn IMonitorQueryable, _>(relative_to);
                rassert!(
                    relative.valid(),
                    "Monitor does not implement IMonitorQueryable"
                );
            }
            core = core.relative_to(relative);
        }
        if let Some(dir) = self.dir {
            core = core.in_direction(dir);
        }

        let result = core.run();
        if !result.valid() {
            return Sp::null();
        }

        let monitor = dynamic_pointer_cast::<Monitor, _>(&result);
        rassert!(
            monitor.valid(),
            "MonitorQueryCore returned a non-Monitor queryable in MonitorQuery"
        );
        monitor
    }

    /// The monitors the query looks at.
    fn mons(&self) -> Vec<MonitorSp> {
        if self.include_disabled {
            self.tracker.all_monitors()
        } else {
            self.tracker.monitors()
        }
    }
}
