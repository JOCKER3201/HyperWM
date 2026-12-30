// HyperWM tests of the `expose_enum_as_mask!` macro.

use hyperwm_utils::expose_enum_as_mask;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
enum Flag {
    A = 1,
    B = 2,
    C = 4,
}

expose_enum_as_mask!(Flag, Flags, u32);

#[test]
fn macros_enums_mask() {
    let ab = Flag::A | Flag::B;
    assert_eq!(ab.bits(), 3);
    assert!(ab.is_set());
    assert_eq!(ab, Flags::new(3));

    assert!((ab & Flag::A).is_set());
    assert!(!(ab & Flag::C).is_set());
    assert_eq!((Flag::A & Flag::B).bits(), 0);

    let mut m = Flags::from(Flag::C);
    m |= Flags::from(Flag::A);
    assert_eq!(m.value(), 5);
    m &= Flags::new(1);
    assert_eq!(m, Flags::from(Flag::A));

    assert_eq!((!Flag::A).bits(), !1u32);
    assert_eq!((!Flags::new(0)).bits(), u32::MAX);
    assert_eq!((m | Flag::B).bits(), 3);
    assert_eq!((m & Flag::A).bits(), 1);
    assert!(!Flags::default().is_set());
}
