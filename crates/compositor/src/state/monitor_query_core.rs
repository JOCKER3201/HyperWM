// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.
//
// The builder methods take and return `Self` by value; the monitors are a borrowed slice and the string criteria are owned.

use hyperwm_backend::output::output::IOutput;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::Sp;
use hyperwm_utils::string::numeric::str_to_number;
use hyperwm_utils::string::string::is_number;

use crate::helpers::math::direction::{Direction, from_char};
use crate::helpers::misc_functions::{is_direction, vec_to_rect_distance_squared};
use crate::log;
use crate::macros::sticks;
use crate::output::i_monitor_queryable::IMonitorQueryable;
use crate::shared_defs::MonitorId;

/// The query over a slice of queryable monitors.
pub struct MonitorQueryCore<'a> {
    monitors: &'a [Sp<dyn IMonitorQueryable>],

    id: Option<MonitorId>,
    name: Option<String>,
    desc: Option<String>,
    str_: Option<String>,
    config_string: Option<String>,
    output: Option<Sp<dyn IOutput>>,
    relative_to: Sp<dyn IMonitorQueryable>,
    dir: Option<Direction>,
    vec: Option<Vector2D>,
}

impl<'a> MonitorQueryCore<'a> {
    /// Creates a query over the monitors.
    pub fn new(monitors: &'a [Sp<dyn IMonitorQueryable>]) -> MonitorQueryCore<'a> {
        MonitorQueryCore {
            monitors,
            id: None,
            name: None,
            desc: None,
            str_: None,
            config_string: None,
            output: None,
            relative_to: Sp::null(),
            dir: None,
            vec: None,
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
    pub fn relative_to(mut self, reference: Sp<dyn IMonitorQueryable>) -> Self {
        self.relative_to = reference;
        self
    }

    /// Queries in a direction.
    pub fn in_direction(mut self, dir: Direction) -> Self {
        self.dir = Some(dir);
        self
    }

    /// Runs the query.
    pub fn run(self) -> Sp<dyn IMonitorQueryable> {
        if let Some(vec) = self.vec
            && self.desc.is_none()
            && self.str_.is_none()
            && self.id.is_none()
            && self.name.is_none()
            && self.output.is_none()
            && self.dir.is_none()
        {
            return self.closest_to(&vec);
        }

        if let Some(dir) = self.dir {
            return self.direction_lookup(&self.relative_to, dir);
        }

        if let Some(config_string) = &self.config_string {
            return self.from_config_string(config_string);
        }

        for m in self.monitors {
            if let Some(desc) = &self.desc
                && !m.description().starts_with(desc.as_str())
            {
                continue;
            }

            if let Some(name) = &self.name
                && *name != m.name()
            {
                continue;
            }

            if let Some(id) = self.id
                && id != m.id()
            {
                continue;
            }

            if let Some(output) = &self.output
                && *output != m.output()
            {
                continue;
            }

            if let Some(vec) = &self.vec
                && !m.logical_box().contains_point(vec)
            {
                continue;
            }

            if let Some(str_) = &self.str_
                && !m.matches_static_selector(str_)
            {
                continue;
            }

            return m.clone();
        }

        Sp::null()
    }

    /// The monitor closest to the point.
    fn closest_to(&self, vec: &Vector2D) -> Sp<dyn IMonitorQueryable> {
        let mut mon: Sp<dyn IMonitorQueryable> = Sp::null();
        for m in self.monitors {
            if m.logical_box().contains_point(vec) {
                mon = m.clone();
                break;
            }
        }

        if !mon.valid() {
            let mut best_distance = 0.0f32;
            let mut p_best_mon: Sp<dyn IMonitorQueryable> = Sp::null();

            for m in self.monitors {
                let box_ = m.logical_box();
                let dist =
                    vec_to_rect_distance_squared(vec, &box_.pos(), &(box_.pos() + box_.size()));

                if dist < best_distance || !p_best_mon.valid() {
                    best_distance = dist;
                    p_best_mon = m.clone();
                }
            }

            if !p_best_mon.valid() {
                log!(Warn, "MonitorQueryCore::closest_to: no close mon???");
                return Sp::null();
            }

            return p_best_mon;
        }

        mon
    }

    /// The monitor next to `monitor` in a direction.
    fn direction_lookup(
        &self,
        ref_: &Sp<dyn IMonitorQueryable>,
        dir: Direction,
    ) -> Sp<dyn IMonitorQueryable> {
        if !ref_.valid() {
            return Sp::null();
        }

        let posa = ref_.position();
        let sizea = ref_.size();

        let mut longest_intersect: i32 = -1;
        let mut longest_intersect_monitor: Sp<dyn IMonitorQueryable> = Sp::null();

        for m in self.monitors {
            if m == ref_ {
                continue;
            }

            let posb = m.position();
            let sizeb = m.size();
            let mut consider = |sticks_: bool, intersectlen: f64| {
                if sticks_ && intersectlen > longest_intersect as f64 {
                    // `longest_intersect` is an `i32`; the length truncates on assignment.
                    longest_intersect = intersectlen as i32;
                    longest_intersect_monitor = m.clone();
                }
            };
            match dir {
                Direction::Left => consider(
                    sticks(posa.x, posb.x + sizeb.x),
                    0.0f64.max((posa.y + sizea.y).min(posb.y + sizeb.y) - posa.y.max(posb.y)),
                ),
                Direction::Right => consider(
                    sticks(posa.x + sizea.x, posb.x),
                    0.0f64.max((posa.y + sizea.y).min(posb.y + sizeb.y) - posa.y.max(posb.y)),
                ),
                Direction::Up => consider(
                    sticks(posa.y, posb.y + sizeb.y),
                    0.0f64.max((posa.x + sizea.x).min(posb.x + sizeb.x) - posa.x.max(posb.x)),
                ),
                Direction::Down => consider(
                    sticks(posa.y + sizea.y, posb.y),
                    0.0f64.max((posa.x + sizea.x).min(posb.x + sizeb.x) - posa.x.max(posb.x)),
                ),
                _ => {}
            }
        }

        if longest_intersect != -1 {
            return longest_intersect_monitor;
        }

        Sp::null()
    }

    /// Looks a monitor up by its config string.
    #[allow(clippy::wrong_self_convention)] // the name is kept
    fn from_config_string(&self, sv: &str) -> Sp<dyn IMonitorQueryable> {
        if sv.is_empty() {
            return Sp::null();
        }

        let first = sv.as_bytes()[0];
        if sv == "current" {
            return self.relative_to.clone();
        } else if is_direction(sv) {
            return self.direction_lookup(&self.relative_to, from_char(first as char));
        } else if first == b'+' || first == b'-' {
            if self.monitors.len() == 1 {
                return self.monitors[0].clone();
            }

            let offset = if first == b'-' { sv } else { &sv[1..] };

            if !is_number(offset, false) {
                log!(
                    Err,
                    "Error in MonitorQueryCore::from_config_string: Not a number in relative."
                );
                return Sp::null();
            }

            let size = self.monitors.len() as i64;
            let mut offset_left = str_to_number::<i32>(offset).unwrap_or(0) as i64;
            offset_left = if offset_left < 0 {
                -((-offset_left) % size)
            } else {
                offset_left % size
            };

            let mut current_place: i64 = 0;
            for (i, m) in self.monitors.iter().enumerate() {
                if *m == self.relative_to {
                    current_place = i as i64;
                    break;
                }
            }

            current_place += offset_left;

            if current_place < 0 {
                current_place += size;
            } else {
                current_place %= size;
            }

            if current_place != current_place.clamp(0, size - 1) {
                log!(
                    Warn,
                    "Error in MonitorQueryCore::from_config_string: the place is out of range after wrapping."
                );
                current_place = current_place.clamp(0, size - 1);
            }

            return self.monitors[current_place as usize].clone();
        } else if is_number(sv, false) {
            let mon_id = str_to_number::<MonitorId>(sv);
            let Ok(mon_id) = mon_id else {
                log!(
                    Err,
                    "Error in MonitorQueryCore::from_config_string: invalid num"
                );
                return Sp::null();
            };

            if mon_id > -1 && mon_id < self.monitors.len() as MonitorId {
                return MonitorQueryCore::new(self.monitors).id(mon_id).run();
            }

            log!(
                Err,
                "Error in MonitorQueryCore::from_config_string: invalid arg 1"
            );
            return Sp::null();
        } else {
            for m in self.monitors {
                if !m.has_output() {
                    continue;
                }

                if m.matches_static_selector(sv) {
                    return m.clone();
                }
            }
        }

        Sp::null()
    }
}
