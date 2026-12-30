// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_utils::string::ConstVarList;

#[test]
fn string_constvarlist() {
    let list_const = ConstVarList::new("hello    world!", 0, 's', true);
    assert_eq!(list_const.get(0), "hello");
    assert_eq!(list_const.get(1), "world!");

    let list_const2 = ConstVarList::new("0 set", 2, ' ', false);
    assert_eq!(list_const2.get(0), "0");
    assert_eq!(list_const2.get(1), "set");
}
