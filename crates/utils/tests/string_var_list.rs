// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_utils::string::VarList;

#[test]
fn string_varlist() {
    let list = VarList::new("hello    world!", 0, 's', true);
    assert_eq!(list.get(0), "hello");
    assert_eq!(list.get(1), "world!");
}
