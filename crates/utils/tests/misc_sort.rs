// HyperWM tests of the comparator-sort idiom.

use hyperwm_utils::misc::sort_by_less;

#[test]
fn misc_sort_by_less() {
    let mut v = vec![5, 3, 9, 1, 3];
    sort_by_less(&mut v, |a, b| a < b);
    assert_eq!(v, [1, 3, 3, 5, 9]);

    sort_by_less(&mut v, |a, b| a > b);
    assert_eq!(v, [9, 5, 3, 3, 1]);
}

#[test]
fn misc_sort_by_less_is_stable() {
    let mut v = vec![(1, 'a'), (0, 'b'), (1, 'c'), (0, 'd')];
    sort_by_less(&mut v, |a, b| a.0 < b.0);
    assert_eq!(v, [(0, 'b'), (0, 'd'), (1, 'a'), (1, 'c')]);
}
