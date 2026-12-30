// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hyperwm_utils::animation::{
    AnimatedType, AnimationConfigTree, AnimationManager, GenericAnimatedVariable,
    IAnimationManager, IBaseAnimatedVariable, SpringCurve, advance_spring,
};
use hyperwm_utils::memory::{
    Object, Up, Wp, dynamic_pointer_cast, make_unique, make_unique_cyclic,
};
use hyperwm_utils::{global, impl_castable};

#[derive(Default)]
struct EmptyContext;

type AnimatedVariable<V> = GenericAnimatedVariable<V, EmptyContext>;
type PAnimVar<V> = Up<AnimatedVariable<V>>;

#[repr(i32)]
#[derive(Clone, Copy, PartialEq)]
enum AvTypes {
    Int = 1,
    Test,
}

#[derive(Clone, Default, PartialEq)]
struct SomeTestType {
    done: bool,
}

impl AnimatedType for SomeTestType {}

global!(static ANIMATION_TREE: AnimationConfigTree);

struct MyAnimationManager {
    base: AnimationManager,
}

impl Object for MyAnimationManager {}
impl_castable!(MyAnimationManager: dyn IAnimationManager);

impl IAnimationManager for MyAnimationManager {
    fn animation_manager(&self) -> &AnimationManager {
        &self.base
    }

    fn schedule_tick(&self) {}

    fn on_ticked(&self) {}
}

trait CreateAnimation: hyperwm_utils::animation::AnimatedType {
    const TYPE: AvTypes;
}
impl CreateAnimation for i32 {
    const TYPE: AvTypes = AvTypes::Int;
}
impl CreateAnimation for SomeTestType {
    const TYPE: AvTypes = AvTypes::Test;
}

impl MyAnimationManager {
    fn tick(&self) {
        for pav in self.base.active_animated_variables.snapshot() {
            if !pav.valid() {
                continue;
            }
            let av = pav.pin();
            if !av.base_animated_variable().ok() || !av.base_animated_variable().is_being_animated()
            {
                continue;
            }

            match av.base_animated_variable().type_.get() {
                t if t == AvTypes::Int as i32 => {
                    let av_int = dynamic_pointer_cast::<AnimatedVariable<i32>, _>(&pav);
                    assert!(av_int.valid(), "Dynamic cast upcast failed");

                    av_int.pin().update(false);
                }
                t if t == AvTypes::Test as i32 => {
                    let av_custom = dynamic_pointer_cast::<AnimatedVariable<SomeTestType>, _>(&pav);
                    assert!(av_custom.valid(), "Dynamic cast upcast failed");

                    if !av.base_animated_variable().enabled() {
                        av.warp(true, false);
                        continue;
                    }

                    let step = av.base_animated_variable().get_curve_step();
                    if step.finished {
                        av.warp(true, false);
                        continue;
                    }

                    av.base_animated_variable().on_update();
                }
                _ => panic!("What are we even doing?"),
            }
        }

        self.base.tick_done();
    }

    fn create_animation<V: CreateAnimation>(
        &self,
        v: V,
        av: &mut PAnimVar<V>,
        animation_config_name: &str,
    ) {
        *av = make_unique(GenericAnimatedVariable::new());

        av.create2(V::TYPE as i32, self, &av.downgrade(), &v);
        av.set_config(ANIMATION_TREE.pin().get_config(animation_config_name));
    }
}

global!(static P_ANIMATION_MANAGER: MyAnimationManager);

fn new_manager() -> Up<MyAnimationManager> {
    make_unique_cyclic(|this| MyAnimationManager {
        base: AnimationManager::new(this),
    })
}

struct Subject {
    a: PAnimVar<i32>,
    b: PAnimVar<i32>,
    c: PAnimVar<SomeTestType>,
}

impl Subject {
    fn new(a: i32, b: i32) -> Subject {
        let mut s = Subject {
            a: Up::null(),
            b: Up::null(),
            c: Up::null(),
        };
        P_ANIMATION_MANAGER
            .pin()
            .create_animation(a, &mut s.a, "default");
        P_ANIMATION_MANAGER
            .pin()
            .create_animation(b, &mut s.b, "internal");
        P_ANIMATION_MANAGER
            .pin()
            .create_animation(SomeTestType::default(), &mut s.c, "default");
        s
    }
}

fn config() {
    P_ANIMATION_MANAGER.set(new_manager());
    ANIMATION_TREE.set(make_unique(AnimationConfigTree::new()));
    let tree = ANIMATION_TREE.pin();

    tree.create_node("global", "");
    tree.create_node("internal", "");

    tree.create_node("foo", "internal");
    tree.create_node("default", "global");
    tree.create_node("bar", "default");

    /*
      internal
        ↳ foo
      global
        ↳ default
          ↳ bar
    */

    let bar_cfg = tree.get_config("bar");
    let internal_cfg = tree.get_config("internal");

    // internal is a root node and should point to itself
    assert!(internal_cfg.p_parent_animation.get() == internal_cfg);
    assert!(internal_cfg.p_values.get() == internal_cfg);

    tree.set_config_for_node("global", 1, 4.0, "default", "asdf");

    assert_eq!(bar_cfg.internal_enabled.get(), -1);
    {
        let pvalues = bar_cfg.p_values.get().lock();
        assert_eq!(pvalues.internal_enabled.get(), 1);
        assert_eq!(pvalues.internal_bezier.get(), "default");
        assert_eq!(pvalues.internal_style.get(), "asdf");
        assert_eq!(pvalues.internal_speed.get(), 4.0);
    }
    assert!(bar_cfg.p_parent_animation.get() == tree.get_config("default"));

    // Overwrite our own values
    tree.set_config_for_node("bar", 1, 4.2, "test", "qwer");

    {
        let pvalues = bar_cfg.p_values.get().lock();
        assert_eq!(pvalues.internal_enabled.get(), 1);
        assert_eq!(pvalues.internal_bezier.get(), "test");
        assert_eq!(pvalues.internal_style.get(), "qwer");
        assert_eq!(pvalues.internal_speed.get(), 4.2);
    }

    // Now overwrite the parent
    tree.set_config_for_node("default", 0, 0.0, "zxcv", "foo");

    {
        // Expecting no change
        let pvalues = bar_cfg.p_values.get().lock();
        assert_eq!(pvalues.internal_enabled.get(), 1);
        assert_eq!(pvalues.internal_bezier.get(), "test");
        assert_eq!(pvalues.internal_style.get(), "qwer");
        assert_eq!(pvalues.internal_speed.get(), 4.2);
    }
}

fn tick_until_done() {
    while P_ANIMATION_MANAGER.pin().base.should_tick_for_next() {
        P_ANIMATION_MANAGER.pin().tick();
    }
}

#[test]
fn animation_animation() {
    config();
    let tree = ANIMATION_TREE.pin();

    tree.create_node("global", "");
    tree.create_node("internal", "");

    tree.create_node("default", "global");
    tree.set_config_for_node("global", 1, 4.0, "default", "asdf");

    let s = Subject::new(0, 0);

    assert_eq!(s.a.value(), 0);
    assert_eq!(s.b.value(), 0);

    // Test destruction of an animated variable
    {
        let s2 = Subject::new(10, 10);
        // Adds them to active
        s2.a.assign(1);
        s2.b.assign(2);
        // We deliberately do not tick here, to make sure the destructor removes active animated variables
    }

    assert!(!P_ANIMATION_MANAGER.pin().base.should_tick_for_next());
    assert!(!s.c.value().done);

    s.a.assign(10);
    s.b.assign(100);
    s.c.assign(SomeTestType { done: true });

    assert!(!s.c.value().done);

    tick_until_done();

    assert_eq!(s.a.value(), 10);
    assert_eq!(s.b.value(), 100);
    assert!(s.c.value().done);

    s.a.set_value(0);
    s.b.set_value(0);

    tick_until_done();

    assert_eq!(s.a.value(), 10);
    assert_eq!(s.b.value(), 100);

    // Test config stuff
    assert_eq!(s.a.get_bezier_name(), "default");
    assert_eq!(s.a.get_style(), "asdf");
    assert!(s.a.enabled());

    tree.get_config("global").internal_enabled.set(0);

    assert!(!s.a.enabled());

    s.a.assign(50);
    P_ANIMATION_MANAGER.pin().tick(); // Expecting a warp
    assert_eq!(s.a.value(), 50);

    // Test missing pValues
    tree.get_config("global").internal_enabled.set(0);
    tree.get_config("default").p_values.reset();

    assert!(!s.a.enabled());
    assert_eq!(s.a.get_bezier_name(), "default");
    assert_eq!(s.a.get_style(), "");
    assert_eq!(s.a.get_percent(), 1.0);

    // Reset
    tree.set_config_for_node("default", 1, 1.0, "default", "");

    //
    // Test callbacks
    //
    let begin_callback_ran = Rc::new(Cell::new(0));
    let update_callback_ran = Rc::new(Cell::new(0));
    let end_callback_ran = Rc::new(Cell::new(0));
    let counter = |c: &Rc<Cell<i32>>| {
        let c = c.clone();
        Rc::new(move |_pav: Wp<dyn IBaseAnimatedVariable>| c.set(c.get() + 1))
    };
    s.a.set_callback_on_begin(counter(&begin_callback_ran), true);
    s.a.set_update_callback(counter(&update_callback_ran));
    s.a.set_callback_on_end(counter(&end_callback_ran), false);

    s.a.set_value_and_warp(42);

    assert_eq!(begin_callback_ran.get(), 0);
    assert_eq!(update_callback_ran.get(), 1);
    assert_eq!(end_callback_ran.get(), 2); // first called when setting the callback, then when warping.

    s.a.assign(1337);
    tick_until_done();

    assert_eq!(begin_callback_ran.get(), 1);
    assert!(update_callback_ran.get() > 2);
    assert_eq!(end_callback_ran.get(), 3);

    let vars: Rc<RefCell<Vec<PAnimVar<i32>>>> = Rc::new(RefCell::new(Vec::new()));
    for _ in 0..10 {
        let mut v = Up::null();
        P_ANIMATION_MANAGER
            .pin()
            .create_animation(1, &mut v, "default");
        v.assign(1337);
        vars.borrow_mut().push(v);
    }

    // test adding / removing vars during a tick
    s.a.reset_all_callbacks();
    {
        let vars = vars.clone();
        s.a.set_update_callback(Rc::new(move |v: Wp<dyn IBaseAnimatedVariable>| {
            let last = vars.borrow().last().unwrap().downgrade();
            if v != last {
                last.pin().warp(true, true);
            }
        }));
    }
    {
        let vars = vars.clone();
        s.a.set_callback_on_end(
            Rc::new(move |_| {
                let mut v = Up::null();
                P_ANIMATION_MANAGER
                    .pin()
                    .create_animation(1, &mut v, "default");
                v.assign(1337);
                vars.borrow_mut().push(v);
            }),
            true,
        );
    }

    s.a.assign(1000000);

    tick_until_done();

    assert_eq!(s.a.value(), 1000000);
    // all vars should be set to 1337
    assert!(vars.borrow().iter().all(|v| v.value() == 1337));

    // test one-time callbacks
    s.a.reset_all_callbacks();
    s.a.set_callback_on_end(counter(&end_callback_ran), true);

    assert_eq!(end_callback_ran.get(), 4);

    s.a.set_value_and_warp(10);

    assert_eq!(end_callback_ran.get(), 4);
    assert_eq!(s.a.value(), 10);

    // test warp
    s.a.assign(3);
    s.a.set_callback_on_end(counter(&end_callback_ran), false);

    s.a.warp(false, true);
    assert_eq!(end_callback_ran.get(), 4);

    s.a.assign(4);
    s.a.warp(true, true);
    assert_eq!(end_callback_ran.get(), 5);

    // test getCurveValue
    s.a.assign(0);
    assert_eq!(s.a.get_curve_value(), 0.0);
    s.a.warp(true, true);
    assert_eq!(s.a.get_curve_value(), 1.0);
    assert_eq!(end_callback_ran.get(), 6);

    // test end callback readding the var
    s.a.assign(5);
    {
        let ecr = end_callback_ran.clone();
        s.a.set_callback_on_end(
            Rc::new(move |v: Wp<dyn IBaseAnimatedVariable>| {
                ecr.set(ecr.get() + 1);
                let pav = dynamic_pointer_cast::<AnimatedVariable<i32>, _>(&v);

                pav.pin().assign(10);
                let ecr2 = ecr.clone();
                pav.pin()
                    .set_callback_on_end(Rc::new(move |_| ecr2.set(ecr2.get() + 1)), true);
            }),
            true,
        );
    }

    tick_until_done();

    assert_eq!(end_callback_ran.get(), 8);
    assert_eq!(s.a.value(), 10);

    // Test duplicate active anim vars are not allowed
    {
        let mgr = || P_ANIMATION_MANAGER.pin();
        assert_eq!(mgr().base.active_animated_variables.len(), 0);
        let mut a: PAnimVar<i32> = Up::null();
        mgr().create_animation(1, &mut a, "default");
        assert_eq!(mgr().base.active_animated_variables.len(), 0);
        a.assign(10);
        assert_eq!(mgr().base.active_animated_variables.len(), 1);
        a.assign(20);
        assert_eq!(mgr().base.active_animated_variables.len(), 1);
        a.warp(true, true);
        assert_eq!(mgr().base.active_animated_variables.len(), 0);
        assert_eq!(a.value(), 20);
    }

    // Test no crash when animation manager gets destroyed
    {
        let mut a: PAnimVar<i32> = Up::null();
        P_ANIMATION_MANAGER
            .pin()
            .create_animation(1, &mut a, "default");
        a.assign(10);
        P_ANIMATION_MANAGER.reset();
        assert!(a.is_animation_manager_dead());
        a.set_value_and_warp(11);
        assert_eq!(a.value(), 11);
        a.assign(12);
        a.warp(true, true);
        assert_eq!(a.value(), 12);
        a.assign(13);
    } // a gets destroyed

    assert!(!P_ANIMATION_MANAGER.valid());

    drop(s);
    ANIMATION_TREE.reset();
}

fn spring(stiffness: f32, damping: f32, mass: f32) -> SpringCurve {
    SpringCurve {
        stiffness,
        damping,
        mass,
        value_epsilon: 0.001,
        velocity_epsilon: 0.001,
    }
}

#[test]
fn animation_spring_advance_uses_elapsed_time() {
    let spring = spring(100.0, 20.0, 1.0);

    let (mut one_ms_value, mut one_ms_velocity) = (0.0f32, 0.0f32);
    let (mut hundred_ms_value, mut hundred_ms_velocity) = (0.0f32, 0.0f32);
    let (mut negative_value, mut negative_velocity) = (0.0f32, 0.0f32);

    advance_spring(&mut one_ms_value, &mut one_ms_velocity, &spring, 0.001);
    advance_spring(
        &mut hundred_ms_value,
        &mut hundred_ms_velocity,
        &spring,
        0.120,
    );
    advance_spring(&mut negative_value, &mut negative_velocity, &spring, -0.001);

    assert!(one_ms_value > 0.0);
    assert!(hundred_ms_value > one_ms_value);
    assert_eq!(negative_value, 0.0);
    assert_eq!(negative_velocity, 0.0);
}

#[test]
fn animation_spring_advances_across_late_ticks() {
    let spring = spring(100.0, 20.0, 1.0);

    let (mut late_value, mut late_velocity) = (0.0f32, 0.0f32);
    let (mut capped_value, mut capped_velocity) = (0.0f32, 0.0f32);

    advance_spring(&mut late_value, &mut late_velocity, &spring, 0.120);
    advance_spring(&mut capped_value, &mut capped_velocity, &spring, 0.050);

    assert!(late_value > capped_value);
    assert!(late_value > 0.25);
}

#[test]
fn animation_spring_does_not_advance_faster_than_elapsed_time() {
    let spring = spring(38.0, 8.0, 2.4);

    let (mut repeated_value, mut repeated_velocity) = (0.0f32, 0.0f32);
    let (mut single_value, mut single_velocity) = (0.0f32, 0.0f32);

    for _ in 0..132 {
        advance_spring(&mut repeated_value, &mut repeated_velocity, &spring, 0.001);
    }

    advance_spring(&mut single_value, &mut single_velocity, &spring, 0.132);

    assert!((repeated_value - single_value).abs() <= 0.0001);
    assert!(repeated_value < 0.5);
}
