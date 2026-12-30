// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Tiled layouts written in Lua: `hyperwm.layout.register(name, provider)`
// adds the tiled layout `lua:<name>` to the workspace algorithm matcher (a
// workspace uses it through the option general:layout or a workspace rule's
// layout). The provider table has `recalculate(ctx)` and may have
// `layout_msg(ctx, message)`. `ctx` has `area` (the workspace's work area as
// `{ x, y, w, h }`), `targets` (the tiled windows in the layout's order, each
// with `index`, `window`, `box` and `place(box)`), and the helpers
// `ctx:grid_cell(i, cols [, rows])`, `ctx:column(i, n)`, `ctx:row(i, n)` and
// `ctx:split(box, side, ratio)`. When `recalculate` fails, the windows are
// arranged in a grid. `layout_msg` returning `false` or a string rejects the
// message. A layout a file registers while it is evaluated is staged in the
// generation's state and goes into the matcher when that state becomes live
// at the commit (`go_live`), after the previous state's layouts were
// unregistered, so a file may register the same name at every reload.
// Layouts are unregistered when their state is retired (a new generation of
// the configuration is committed; `reset`) or dropped.
//
// The algorithm (`LuaTiledAlgorithm`) keeps its targets in order: a new
// target goes last, `swapwindow` swaps two, `movewindow` moves one a place
// forward (left, up) or back (right, down), focus cycles through them.

//! Tiled layouts written in Lua.

use std::any::TypeId;
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use hyperwm_compositor::config::shared::config_errors::{
    ConfigErrorCode, ConfigErrorLevel, ErrorResult, config_error as layout_error,
};
use hyperwm_compositor::helpers::math::direction::Direction;
use hyperwm_compositor::layout::algorithm::mode_algorithm::{IModeAlgorithm, ModeAlgorithmBase};
use hyperwm_compositor::layout::algorithm::tiled_algorithm::ITiledAlgorithm;
use hyperwm_compositor::layout::layout_manager::RectCorner;
use hyperwm_compositor::layout::space::space::RecalculateReason;
use hyperwm_compositor::layout::supplementary::workspace_algo_matcher::algo_matcher;
use hyperwm_compositor::layout::target::target::{ITarget, TARGET_UPDATE_NONE};
use hyperwm_lua::Reset;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_unique};
use hyperwm_utils::upcast;
use mlua::{
    Lua, MetaMethod, RegistryKey, Result as LuaResult, Table, UserData, UserDataMethods, Value,
    WeakLua,
};

use super::events::{protected_call, report_runtime_error};
use super::objects::{TIMEOUT_EVENT, config_error, push_window};

/// A layout name with the `lua:` prefix.
pub fn normalize_name(name: &str) -> String {
    if name.starts_with("lua:") {
        name.to_string()
    } else {
        format!("lua:{name}")
    }
}

/// A box with negative sizes clamped to 0.
fn no_negative_size(b: CBox) -> CBox {
    CBox::new(b.x, b.y, b.w.max(0.0), b.h.max(0.0))
}

// ---------------------------------------------------------------------------
// Boxes and the context

fn push_box(lua: &Lua, b: CBox) -> LuaResult<Table> {
    let t = lua.create_table()?;
    t.set("x", b.x)?;
    t.set("y", b.y)?;
    t.set("w", b.w)?;
    t.set("h", b.h)?;
    Ok(t)
}

fn box_from_value(value: &Value) -> Option<CBox> {
    let Value::Table(t) = value else {
        return None;
    };
    let num = |k: &str| -> Option<f64> {
        match t.get::<Value>(k).ok()? {
            Value::Integer(i) => Some(i as f64),
            Value::Number(n) => Some(n),
            _ => None,
        }
    };
    Some(CBox::new(num("x")?, num("y")?, num("w")?, num("h")?))
}

fn integer_arg(value: &Value, what: &str) -> LuaResult<i64> {
    match value {
        Value::Integer(i) => Ok(*i),
        Value::Number(n) if n.fract() == 0.0 => Ok(*n as i64),
        other => Err(config_error(format!(
            "{what}: expected an integer, got {}",
            other.type_name()
        ))),
    }
}

/// `ctx.area` of a context table.
fn ctx_area(ctx: &Table) -> CBox {
    ctx.get::<Value>("area")
        .ok()
        .and_then(|v| box_from_value(&v))
        .unwrap_or_default()
}

/// The number of `ctx.targets`.
fn ctx_target_count(ctx: &Table) -> usize {
    match ctx.get::<Value>("targets") {
        Ok(Value::Table(t)) => t.raw_len(),
        _ => 0,
    }
}

/// `ctx:grid_cell(i, cols [, rows])`: the box of cell `i` (1-based, row by
/// row) of a grid over the area; `rows` defaults to what the targets need.
fn ctx_grid_cell(
    lua: &Lua,
    (ctx, i, cols, rows): (Table, Value, Value, Value),
) -> LuaResult<Table> {
    let area = ctx_area(&ctx);
    let index = integer_arg(&i, "grid_cell: bad argument 2")?.max(1);
    let width = integer_arg(&cols, "grid_cell: bad argument 3")?.max(1);
    let rows = match rows {
        Value::Integer(r) => r.max(1),
        Value::Number(r) => (r as i64).max(1),
        _ => {
            let count = ctx_target_count(&ctx).max(1) as f64;
            ((count / width as f64).ceil() as i64).max(1)
        }
    };
    let row = (index - 1) / width;
    let col = (index - 1) % width;
    push_box(
        lua,
        no_negative_size(CBox::new(
            area.x + area.w * col as f64 / width as f64,
            area.y + area.h * row as f64 / rows as f64,
            area.w / width as f64,
            area.h / rows as f64,
        )),
    )
}

/// `ctx:column(i, n)`: column `i` of `n` equal columns.
fn ctx_column(lua: &Lua, (ctx, i, n): (Table, Value, Value)) -> LuaResult<Table> {
    let area = ctx_area(&ctx);
    let index = integer_arg(&i, "column: bad argument 2")?.max(1);
    let count = integer_arg(&n, "column: bad argument 3")?.max(1);
    push_box(
        lua,
        no_negative_size(CBox::new(
            area.x + area.w * (index - 1) as f64 / count as f64,
            area.y,
            area.w / count as f64,
            area.h,
        )),
    )
}

/// `ctx:row(i, n)`: row `i` of `n` equal rows.
fn ctx_row(lua: &Lua, (ctx, i, n): (Table, Value, Value)) -> LuaResult<Table> {
    let area = ctx_area(&ctx);
    let index = integer_arg(&i, "row: bad argument 2")?.max(1);
    let count = integer_arg(&n, "row: bad argument 3")?.max(1);
    push_box(
        lua,
        no_negative_size(CBox::new(
            area.x,
            area.y + area.h * (index - 1) as f64 / count as f64,
            area.w,
            area.h / count as f64,
        )),
    )
}

/// `ctx:split(box, side, ratio)`: the part of `box` at `side` (left, right,
/// top or up, bottom or down) that takes `ratio` (0 to 1) of it.
fn ctx_split(
    lua: &Lua,
    (_ctx, area, side, ratio): (Value, Value, Value, Value),
) -> LuaResult<Table> {
    let Some(area) = box_from_value(&area) else {
        return Err(config_error(
            "ctx:split expects a box table as first argument",
        ));
    };
    let side = match side {
        Value::String(s) => s.to_string_lossy(),
        other => {
            return Err(config_error(format!(
                "split: bad argument 2: expected a string, got {}",
                other.type_name()
            )));
        }
    };
    let ratio = match ratio {
        Value::Integer(i) => i as f64,
        Value::Number(n) => n,
        other => {
            return Err(config_error(format!(
                "split: bad argument 3: expected a number, got {}",
                other.type_name()
            )));
        }
    }
    .clamp(0.0, 1.0);
    let b = match side.as_str() {
        "left" => CBox::new(area.x, area.y, area.w * ratio, area.h),
        "right" => CBox::new(
            area.x + area.w * (1.0 - ratio),
            area.y,
            area.w * ratio,
            area.h,
        ),
        "top" | "up" => CBox::new(area.x, area.y, area.w, area.h * ratio),
        "bottom" | "down" => CBox::new(
            area.x,
            area.y + area.h * (1.0 - ratio),
            area.w,
            area.h * ratio,
        ),
        _ => {
            return Err(config_error(
                "ctx:split side must be left, right, top, or bottom",
            ));
        }
    };
    push_box(lua, no_negative_size(b))
}

/// A target in a context.
pub struct LuaLayoutTarget {
    target: Wp<dyn ITarget>,
    index: usize,
}

impl UserData for LuaLayoutTarget {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        fn place(this: &LuaLayoutTarget, value: &Value) -> LuaResult<()> {
            let target = this.target.lock();
            if !target.valid() {
                return Ok(());
            }
            let Some(b) = box_from_value(value) else {
                return Err(config_error(
                    "LayoutTarget: place expects a box table { x, y, w, h }",
                ));
            };
            target.set_position_global_box(no_negative_size(b), TARGET_UPDATE_NONE);
            Ok(())
        }
        methods.add_method("place", |_, this, value: Value| place(this, &value));
        methods.add_method("set_box", |_, this, value: Value| place(this, &value));
        methods.add_meta_method(MetaMethod::Index, |lua, this, key: Value| {
            let Some(key) = key.as_string().map(|s| s.to_string_lossy()) else {
                return Ok(Value::Nil);
            };
            let target = this.target.lock();
            if !target.valid() {
                return Ok(Value::Nil);
            }
            Ok(match key.as_str() {
                "index" => Value::Integer(this.index as i64),
                "window" => push_window(lua, &target.window())?,
                "box" => Value::Table(push_box(lua, target.position())?),
                _ => Value::Nil,
            })
        });
        methods.add_meta_method(MetaMethod::ToString, |_, this, ()| {
            Ok(if this.target.lock().valid() {
                format!("hyperwm.LayoutTarget({})", this.index)
            } else {
                "hyperwm.LayoutTarget(expired)".to_string()
            })
        });
        methods.add_meta_function(
            MetaMethod::NewIndex,
            |_, _: mlua::MultiValue| -> LuaResult<()> {
                Err(config_error("attempt to modify read-only hyperwm object"))
            },
        );
    }
}

/// Builds a context table.
fn push_context(lua: &Lua, area: CBox, targets: &[Sp<dyn ITarget>]) -> LuaResult<Table> {
    let ctx = lua.create_table()?;
    ctx.set("area", push_box(lua, area)?)?;
    let list = lua.create_table()?;
    for (i, target) in targets.iter().enumerate() {
        list.raw_set(
            i + 1,
            lua.create_userdata(LuaLayoutTarget {
                target: target.downgrade(),
                index: i + 1,
            })?,
        )?;
    }
    ctx.set("targets", list)?;
    ctx.set("grid_cell", lua.create_function(ctx_grid_cell)?)?;
    ctx.set("column", lua.create_function(ctx_column)?)?;
    ctx.set("row", lua.create_function(ctx_row)?)?;
    ctx.set("split", lua.create_function(ctx_split)?)?;
    Ok(ctx)
}

// ---------------------------------------------------------------------------
// Providers and the algorithm

/// A registered provider table.
pub struct LuaLayoutProvider {
    name: String,
    lua: WeakLua,
    /// The provider table; `None` once the provider is unregistered.
    table: RefCell<Option<RegistryKey>>,
    /// The messages reported already (each once).
    reported: RefCell<BTreeSet<String>>,
}

/// What calling a provider function gave.
enum CallResult {
    /// The table has no such function (or the provider is gone).
    Missing,
    /// The function returned this value.
    Returned(Value),
}

impl LuaLayoutProvider {
    /// Calls a function of the provider table with a fresh context.
    fn call(
        &self,
        function: &str,
        area: CBox,
        targets: &[Sp<dyn ITarget>],
        message: Option<&str>,
    ) -> Result<CallResult, String> {
        let Some(lua) = self.lua.try_upgrade() else {
            return Ok(CallResult::Missing);
        };
        let table: Table = {
            let key = self.table.borrow();
            let Some(key) = key.as_ref() else {
                return Ok(CallResult::Missing);
            };
            lua.registry_value(key)
                .map_err(|e| hyperwm_lua::engine::error_message(&e))?
        };
        let Ok(Value::Function(f)) = table.get::<Value>(function) else {
            return Ok(CallResult::Missing);
        };
        let ctx = push_context(&lua, area, targets)
            .map_err(|e| hyperwm_lua::engine::error_message(&e))?;
        let result: Value = match message {
            Some(m) => protected_call(&lua, &f, (ctx, m), TIMEOUT_EVENT),
            None => protected_call(&lua, &f, ctx, TIMEOUT_EVENT),
        }
        .map_err(|e| format!("hyperwm.layout \"{}\" {function}: {e}", self.name))?;
        Ok(CallResult::Returned(result))
    }

    /// Reports an error once.
    fn report(&self, message: &str) {
        if !self.reported.borrow_mut().insert(message.to_string()) {
            return;
        }
        if let Some(lua) = self.lua.try_upgrade() {
            report_runtime_error(&lua, message);
        }
    }
}

/// The tiled algorithm of a layout written in Lua.
pub struct LuaTiledAlgorithm {
    mode: ModeAlgorithmBase,
    provider: Rc<LuaLayoutProvider>,
    targets: Mut<Vec<Wp<dyn ITarget>>>,
}

impl Object for LuaTiledAlgorithm {}
hyperwm_utils::impl_castable!(LuaTiledAlgorithm: dyn ITiledAlgorithm, dyn IModeAlgorithm);

impl LuaTiledAlgorithm {
    /// Creates the algorithm, with the base set up once it is held.
    pub fn create(provider: Rc<LuaLayoutProvider>) -> Up<LuaTiledAlgorithm> {
        let algo = make_unique(LuaTiledAlgorithm {
            mode: ModeAlgorithmBase::new(),
            provider,
            targets: Mut::new(Vec::new()),
        });
        algo.mode
            .init(upcast!(algo.downgrade(), dyn IModeAlgorithm));
        algo
    }

    /// The live targets, in order (the gone ones are dropped).
    fn live_targets(&self) -> Vec<Sp<dyn ITarget>> {
        self.targets.erase_if(|t| !t.lock().valid());
        self.targets
            .snapshot()
            .iter()
            .map(|t| t.lock())
            .filter(|t| t.valid())
            .collect()
    }

    /// The work area of the algorithm's space.
    fn work_area(&self) -> Option<CBox> {
        let parent = self.mode.parent.lock();
        if !parent.valid() {
            return None;
        }
        let space = parent.space();
        if !space.valid() {
            return None;
        }
        Some(space.work_area(false))
    }

    /// Arranges the targets in a grid (when the provider failed).
    fn apply_default_grid(&self, targets: &[Sp<dyn ITarget>], area: CBox) {
        if targets.is_empty() {
            return;
        }
        let count = targets.len();
        let cols = ((count as f64).sqrt().ceil() as usize).max(1);
        let rows = count.div_ceil(cols).max(1);
        for (i, target) in targets.iter().enumerate() {
            let col = (i % cols) as f64;
            let row = (i / cols) as f64;
            target.set_position_global_box(
                no_negative_size(CBox::new(
                    area.x + area.w * col / cols as f64,
                    area.y + area.h * row / rows as f64,
                    area.w / cols as f64,
                    area.h / rows as f64,
                )),
                TARGET_UPDATE_NONE,
            );
        }
    }
}

impl IModeAlgorithm for LuaTiledAlgorithm {
    fn mode_algorithm_base(&self) -> &ModeAlgorithmBase {
        &self.mode
    }

    fn new_target(&self, target: Sp<dyn ITarget>) {
        self.targets.push(target.downgrade());
        self.recalculate(RecalculateReason::Unknown);
    }

    fn moved_target(&self, target: Sp<dyn ITarget>, focal_point: Option<Vector2D>) {
        let _ = focal_point;
        self.new_target(target);
    }

    fn remove_target(&self, target: Sp<dyn ITarget>) {
        self.targets
            .erase_if(|t| !t.lock().valid() || t.lock() == target);
        self.recalculate(RecalculateReason::Unknown);
    }

    fn resize_target(&self, delta: Vector2D, target: Sp<dyn ITarget>, corner: RectCorner) {
        let _ = (delta, target, corner);
        self.recalculate(RecalculateReason::Unknown);
    }

    fn recalculate(&self, reason: RecalculateReason) {
        let _ = reason;
        let targets = self.live_targets();
        if targets.is_empty() {
            return;
        }
        let Some(area) = self.work_area() else {
            return;
        };
        let ok = match self.provider.call("recalculate", area, &targets, None) {
            Ok(CallResult::Returned(_)) => true,
            Ok(CallResult::Missing) => false,
            Err(e) => {
                self.provider.report(&e);
                false
            }
        };
        if !ok {
            self.apply_default_grid(&targets, area);
        }
    }

    fn swap_targets(&self, a: Sp<dyn ITarget>, b: Sp<dyn ITarget>) {
        let mut targets = self.targets.get();
        let ia = targets.iter().position(|t| t.lock() == a);
        let ib = targets.iter().position(|t| t.lock() == b);
        match (ia, ib) {
            (Some(ia), Some(ib)) => targets.swap(ia, ib),
            (Some(ia), None) => targets[ia] = b.downgrade(),
            (None, Some(ib)) => targets[ib] = a.downgrade(),
            (None, None) => {}
        }
        self.targets.set(targets);
        self.recalculate(RecalculateReason::Unknown);
    }

    fn move_target_in_direction(&self, t: Sp<dyn ITarget>, dir: Direction, silent: bool) {
        let _ = silent;
        let mut targets = self.targets.get();
        let Some(i) = targets.iter().position(|x| x.lock() == t) else {
            return;
        };
        match dir {
            Direction::Left | Direction::Up if i > 0 => targets.swap(i, i - 1),
            Direction::Right | Direction::Down if i + 1 < targets.len() => targets.swap(i, i + 1),
            _ => return,
        }
        self.targets.set(targets);
        self.recalculate(RecalculateReason::Unknown);
    }

    fn layout_msg(&self, sv: &str) -> ErrorResult {
        let targets = self.live_targets();
        let Some(area) = self.work_area() else {
            return Ok(());
        };
        let result = match self.provider.call("layout_msg", area, &targets, Some(sv)) {
            Ok(CallResult::Missing) => return Ok(()),
            Ok(CallResult::Returned(Value::Boolean(false))) => layout_error(
                format!("lua layout {} rejected layoutmsg", self.provider.name),
                ConfigErrorLevel::Error,
                ConfigErrorCode::InvalidArgument,
            ),
            Ok(CallResult::Returned(Value::String(s))) => layout_error(
                s.to_string_lossy(),
                ConfigErrorLevel::Error,
                ConfigErrorCode::InvalidArgument,
            ),
            Ok(CallResult::Returned(_)) => Ok(()),
            Err(e) => {
                self.provider.report(&e);
                return layout_error(e, ConfigErrorLevel::Error, ConfigErrorCode::ExecutionFailed);
            }
        };
        self.recalculate(RecalculateReason::Unknown);
        result
    }

    fn predict_size_for_new_target(&self) -> Option<Vector2D> {
        self.work_area().map(|a| a.size())
    }
}

impl ITiledAlgorithm for LuaTiledAlgorithm {
    fn get_next_candidate(&self, old: Sp<dyn ITarget>) -> Sp<dyn ITarget> {
        let targets = self.live_targets();
        if targets.is_empty() {
            return Sp::null();
        }
        let Some(i) = targets.iter().position(|t| *t == old) else {
            return targets[targets.len() - 1].clone();
        };
        if targets.len() == 1 {
            return Sp::null();
        }
        targets[(i + 1) % targets.len()].clone()
    }

    fn layout_name(&self) -> Option<String> {
        Some(self.provider.name.clone())
    }
}

// ---------------------------------------------------------------------------
// Registration

/// The layouts a state registered (its app data); dropping it unregisters
/// them.
#[derive(Default)]
struct LayoutStore {
    registered: RefCell<Vec<Rc<LuaLayoutProvider>>>,
    /// Layouts the files registered while the state was evaluated; they go
    /// into the matcher when the state becomes live.
    staged: RefCell<Vec<Rc<LuaLayoutProvider>>>,
}

impl Drop for LayoutStore {
    fn drop(&mut self) {
        let all = std::mem::take(self.registered.get_mut());
        unregister(all);
        release_tables(&std::mem::take(self.staged.get_mut()));
    }
}

/// Drops the provider tables of layouts that never reached the matcher.
fn release_tables(providers: &[Rc<LuaLayoutProvider>]) {
    for p in providers {
        let old = p.table.borrow_mut().take();
        drop(old);
    }
}

/// Puts a provider into the workspace algorithm matcher; `false` when the
/// name is taken.
fn register_in_matcher(provider: &Rc<LuaLayoutProvider>) -> bool {
    let factory_provider = provider.clone();
    algo_matcher().register_tiled_algo(
        &provider.name,
        TypeId::of::<LuaTiledAlgorithm>(),
        Rc::new(move || {
            upcast!(
                LuaTiledAlgorithm::create(factory_provider.clone()),
                dyn ITiledAlgorithm
            )
        }),
    )
}

/// Unregisters providers: their tables first (unregistering recalculates).
fn unregister(providers: Vec<Rc<LuaLayoutProvider>>) {
    for p in &providers {
        let old = p.table.borrow_mut().take();
        drop(old);
    }
    for p in &providers {
        algo_matcher().unregister_algo(&p.name);
    }
}

fn store(lua: &Lua) -> Option<Rc<LayoutStore>> {
    lua.app_data_ref::<Rc<LayoutStore>>().map(|s| s.clone())
}

/// Adds `hyperwm.layout` to a new state.
pub fn register(lua: &Lua, api: &Table) -> LuaResult<()> {
    lua.set_app_data(Rc::new(LayoutStore::default()));
    let t = lua.create_table()?;
    t.set("register", lua.create_function(layout_register)?)?;
    api.set("layout", t)?;
    Ok(())
}

/// Unregisters the layouts of a state that is retired (the reset hook of
/// the engine).
pub fn reset(lua: &Lua, _reset: Reset) {
    let Some(store) = store(lua) else {
        return;
    };
    let dropped: Vec<Rc<LuaLayoutProvider>> = std::mem::take(&mut *store.registered.borrow_mut());
    unregister(dropped);
    release_tables(&std::mem::take(&mut *store.staged.borrow_mut()));
}

/// Registers the layouts a state's files staged, when the state becomes
/// live (the live hook of the engine; the previous state's layouts are
/// unregistered by then).
pub fn go_live(lua: &Lua) {
    let Some(store) = store(lua) else {
        return;
    };
    let staged: Vec<Rc<LuaLayoutProvider>> = std::mem::take(&mut *store.staged.borrow_mut());
    for provider in staged {
        if register_in_matcher(&provider) {
            store.registered.borrow_mut().push(provider);
        } else {
            report_runtime_error(
                lua,
                &format!(
                    "hyperwm.layout.register: layout '{}' is already registered",
                    provider.name
                ),
            );
            release_tables(&[provider]);
        }
    }
}

/// The errors the layouts of a state reported (each once), for tests and
/// diagnostics.
pub fn reported_errors(lua: &Lua) -> Vec<String> {
    store(lua).map_or_else(Vec::new, |s| {
        s.registered
            .borrow()
            .iter()
            .flat_map(|p| p.reported.borrow().iter().cloned().collect::<Vec<_>>())
            .collect()
    })
}

/// The layouts a state registered, then those it staged while its files are
/// evaluated (for tests and diagnostics).
pub fn registered_layouts(lua: &Lua) -> Vec<String> {
    store(lua).map_or_else(Vec::new, |s| {
        s.registered
            .borrow()
            .iter()
            .chain(s.staged.borrow().iter())
            .map(|p| p.name.clone())
            .collect()
    })
}

/// `hyperwm.layout.register(name, provider)`.
fn layout_register(lua: &Lua, (name, provider): (Value, Value)) -> LuaResult<()> {
    const FN: &str = "hyperwm.layout.register";
    let name = match name {
        Value::String(s) => s.to_string_lossy(),
        other => {
            return Err(config_error(format!(
                "{FN}: bad argument 1: expected a string, got {}",
                other.type_name()
            )));
        }
    };
    let Value::Table(provider) = provider else {
        return Err(config_error(format!("{FN}: provider must be a table")));
    };
    if name.is_empty() || name == "lua:" {
        return Err(config_error(format!("{FN}: layout name cannot be empty")));
    }
    let name = normalize_name(&name);
    if !matches!(provider.get::<Value>("recalculate")?, Value::Function(_)) {
        return Err(config_error(format!(
            "{FN}: provider table must define recalculate(ctx)"
        )));
    }

    let store =
        store(lua).ok_or_else(|| config_error(format!("{FN}: layouts are not available here")))?;
    let lua_provider = Rc::new(LuaLayoutProvider {
        name: name.clone(),
        lua: lua.weak(),
        table: RefCell::new(Some(lua.create_registry_value(provider)?)),
        reported: RefCell::new(BTreeSet::new()),
    });

    let taken =
        |list: &RefCell<Vec<Rc<LuaLayoutProvider>>>| list.borrow().iter().any(|p| p.name == name);
    if hyperwm_lua::engine::is_evaluating(lua) {
        // a generation being evaluated: the live state may still hold the
        // name; the layout goes into the matcher at the commit (go_live)
        if taken(&store.staged) || taken(&store.registered) {
            release_tables(&[lua_provider]);
            return Err(config_error(format!(
                "{FN}: layout '{name}' is already registered"
            )));
        }
        store.staged.borrow_mut().push(lua_provider);
        hyperwm_lua::engine::callback_registered(lua);
        return Ok(());
    }
    if !register_in_matcher(&lua_provider) {
        let old = lua_provider.table.borrow_mut().take();
        drop(old);
        return Err(config_error(format!(
            "{FN}: layout '{name}' is already registered"
        )));
    }
    store.registered.borrow_mut().push(lua_provider);
    hyperwm_lua::engine::callback_registered(lua);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(lua: &Lua, targets: usize) -> Table {
        let ctx = lua.create_table().unwrap();
        ctx.set(
            "area",
            push_box(lua, CBox::new(0.0, 0.0, 1000.0, 600.0)).unwrap(),
        )
        .unwrap();
        let list = lua.create_table().unwrap();
        for i in 0..targets {
            list.raw_set(i + 1, i as i64).unwrap();
        }
        ctx.set("targets", list).unwrap();
        ctx.set("grid_cell", lua.create_function(ctx_grid_cell).unwrap())
            .unwrap();
        ctx.set("column", lua.create_function(ctx_column).unwrap())
            .unwrap();
        ctx.set("row", lua.create_function(ctx_row).unwrap())
            .unwrap();
        ctx.set("split", lua.create_function(ctx_split).unwrap())
            .unwrap();
        ctx
    }

    fn eval_box(lua: &Lua, ctx: &Table, code: &str) -> CBox {
        lua.globals().set("ctx", ctx.clone()).unwrap();
        let v: Value = lua.load(code).eval().unwrap();
        box_from_value(&v).expect("a box")
    }

    #[test]
    fn layout_context_helpers_divide_the_area() {
        let lua = Lua::new();
        let c = ctx(&lua, 3);
        assert_eq!(
            eval_box(&lua, &c, "return ctx:column(2, 4)"),
            CBox::new(250.0, 0.0, 250.0, 600.0)
        );
        assert_eq!(
            eval_box(&lua, &c, "return ctx:row(3, 3)"),
            CBox::new(0.0, 400.0, 1000.0, 200.0)
        );
        // 3 targets in 2 columns need 2 rows; cell 3 is the second row's first
        assert_eq!(
            eval_box(&lua, &c, "return ctx:grid_cell(3, 2)"),
            CBox::new(0.0, 300.0, 500.0, 300.0)
        );
        assert_eq!(
            eval_box(&lua, &c, "return ctx:grid_cell(2, 2, 1)"),
            CBox::new(500.0, 0.0, 500.0, 600.0)
        );
        assert_eq!(
            eval_box(&lua, &c, "return ctx:split(ctx.area, 'right', 0.25)"),
            CBox::new(750.0, 0.0, 250.0, 600.0)
        );
        assert_eq!(
            eval_box(&lua, &c, "return ctx:split(ctx.area, 'down', 2)"),
            CBox::new(0.0, 0.0, 1000.0, 600.0)
        );
        lua.globals().set("ctx", c).unwrap();
        let err = lua.load("return ctx:split(ctx.area, 'middle', 0.5)").exec();
        assert!(err.is_err());
    }

    #[test]
    fn layout_names_get_the_lua_prefix() {
        assert_eq!(normalize_name("columns"), "lua:columns");
        assert_eq!(normalize_name("lua:columns"), "lua:columns");
    }
}
