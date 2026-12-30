// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_utils::string::VarList2;

#[test]
fn string_varlist2() {
    let mut var_list2 = VarList2::new_str("0 set", 2, ' ', false, true);
    assert_eq!(var_list2.get(0), "0");
    assert_eq!(var_list2.get(1), "set");

    var_list2.append("Hello".to_string());

    assert_eq!(var_list2.get(1), "set");
    assert_eq!(var_list2.get(2), "Hello");
    assert_eq!(var_list2.get(3), "");
    assert!(var_list2.contains("set"));
    assert!(!var_list2.contains("sett"));
    assert!(!var_list2.contains(""));
    assert_eq!(var_list2.size(), 3);

    let var_list2_b = VarList2::new_str("hello, world\\, ok?", 0, ',', true, true);
    assert_eq!(var_list2_b.get(0), "hello");
    assert_eq!(var_list2_b.get(1), "world, ok?");

    let var_list2_c = VarList2::new_str("hello, , ok?", 0, ',', true, true);
    assert_eq!(var_list2_c.get(0), "hello");
    assert_eq!(var_list2_c.get(1), "ok?");

    let var_list2_d = VarList2::new_str("\\\\, , ok?", 0, ',', true, true);
    assert_eq!(var_list2_d.get(0), "\\");
    assert_eq!(var_list2_d.get(1), "ok?");

    let var_list2_e = VarList2::new_str("\\, , ok?", 0, ',', true, true);
    assert_eq!(var_list2_e.get(0), ",");
    assert_eq!(var_list2_e.get(1), "ok?");

    let var_list2_f = VarList2::new_str("Hello, world\\\\, ok?", 0, ',', true, true);
    assert_eq!(var_list2_f.get(0), "Hello");
    assert_eq!(var_list2_f.get(1), "world\\");
    assert_eq!(var_list2_f.get(2), "ok?");

    let var_list2_g = VarList2::new_str("Hello,\\, ok?", 0, ',', true, true);
    assert_eq!(var_list2_g.get(0), "Hello");
    assert_eq!(var_list2_g.get(1), ", ok?");

    let var_list2_h = VarList2::new_str("Hello,\\\\, ok?", 0, ',', true, true);
    assert_eq!(var_list2_h.get(0), "Hello");
    assert_eq!(var_list2_h.get(1), "\\");
    assert_eq!(var_list2_h.get(2), "ok?");

    let var_list2_i = VarList2::new_str("Hello,\\, ok?", 0, ',', true, false);
    assert_eq!(var_list2_i.get(0), "Hello");
    assert_eq!(var_list2_i.get(1), "\\");
    assert_eq!(var_list2_i.get(2), "ok?");

    let var_list2_j = VarList2::new_str("", 0, ',', true, false);
    assert_eq!(var_list2_j.get(0), "");

    let var_list2_k = VarList2::new_str(",\\, ok?", 0, ',', true, true);
    assert_eq!(var_list2_k.get(0), ", ok?");

    let var_list2_l = VarList2::new_str("Hello, world", 0, ',', true, true);
    assert_eq!(var_list2_l.join(" ", 0, 0), "Hello world");
    assert_eq!(var_list2_l.join(" ", 0, 1000), "Hello world");
    assert_eq!(var_list2_l.join(" ", 0, 1), "Hello");
}
