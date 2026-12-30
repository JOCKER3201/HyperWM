// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit portal; docs/PICTURE.md.
//
// Tests of the picker data protocol: the workspace list (version 3) and the
// lists, selections and regions of the rest of the module. Each check fails
// its test at once with its message.

use hyperwm_portal::picker_data::{
    Selection, SelectionType, WorkspaceEntry, escape_markup, format_selection, parse_output_list,
    parse_region, parse_window_list, parse_workspace_list, parse_workspace_list_v3,
    workspace_label,
};

fn expect(condition: bool, message: &str) {
    assert!(condition, "{message}");
}

fn ws_selection(id: u64) -> Selection {
    Selection {
        type_: SelectionType::Workspace,
        workspace_id: id,
        ..Default::default()
    }
}

#[test]
fn test_workspace_list_v3() {
    let numbered: &[u8] = b"42[HN>]1:1[HM>]1:4:DP-3[HE>]";
    let named: &[u8] = b"44[HN>]3:dev[HM>]2:4:DP-18:HDMI-A-1[HE>]";
    let joined = [numbered, b"43[HN>]3:dev[HM>]0:[HE>]", named].concat();
    let workspaces = parse_workspace_list_v3(&joined);
    expect(
        workspaces.len() == 3,
        "V3 workspace parser rejected numbered, named, or concatenated records",
    );
    expect(
        workspaces[0].id == 42 && workspaces[0].name == "1" && workspaces[0].outputs == ["DP-3"],
        "V3 workspace parser mixed up numbered workspace fields",
    );
    expect(
        workspaces[1].id == 43 && workspaces[1].name == "dev" && workspaces[1].outputs.is_empty(),
        "V3 workspace parser rejected a workspace without outputs",
    );
    expect(
        workspaces[2].id == 44
            && workspaces[2].name == workspaces[1].name
            && workspaces[2].outputs == ["DP-1", "HDMI-A-1"],
        "V3 workspace parser confused duplicate names or multiple outputs",
    );
    expect(
        workspace_label(&workspaces[0]) == "Workspace 1 on monitor DP-3",
        "numbered workspace label is incorrect",
    );
    expect(
        workspace_label(&workspaces[1]) == "Workspace dev",
        "workspace label without outputs is incorrect",
    );
    expect(
        workspace_label(&workspaces[2]) == "Workspace dev on monitors DP-1, HDMI-A-1",
        "multi-output workspace label is incorrect",
    );
    for workspace in &workspaces {
        expect(
            format_selection(&ws_selection(workspace.id), false)
                == format!("[SELECTION]/workspace-id:{}\n", workspace.id),
            "V3 workspace selection did not serialize only its tracker id",
        );
    }

    let duplicates = parse_workspace_list_v3(&[numbered, b"45[HN>]1:1[HM>]1:4:DP-4[HE>]"].concat());
    expect(
        duplicates.len() == 2
            && duplicates[0].id == 42
            && duplicates[1].id == 45
            && duplicates[0].name == duplicates[1].name
            && workspace_label(&duplicates[1]) == "Workspace 1 on monitor DP-4",
        "V3 workspace parser lost duplicate numbered names on different monitors",
    );

    let labels = parse_workspace_list_v3(
        b"46[HN>]1:2[HM>]0:[HE>]47[HN>]4:code[HM>]1:4:DP-2[HE>]48[HN>]1:3[HM>]3:4:DP-14:DP-24:DP-3[HE>]",
    );
    expect(
        labels.len() == 3,
        "V3 workspace parser rejected additional numbered or named records",
    );
    expect(
        workspace_label(&labels[0]) == "Workspace 2",
        "numbered workspace label without outputs is incorrect",
    );
    expect(
        workspace_label(&labels[1]) == "Workspace code on monitor DP-2",
        "named single-output workspace label is incorrect",
    );
    expect(
        workspace_label(&labels[2]) == "Workspace 3 on monitors DP-1, DP-2, DP-3",
        "numbered workspace label with three outputs is incorrect",
    );

    let name = "dev[HN>][HM>][HE>]:;\n\r\u{e9}[SELECTION]/workspace-id:99";
    let output = "DP[HE>][HM>][HN>]:;\n\u{65e5}";
    let special_list = format!(
        "18446744073709551615[HN>]{}:{}[HM>]2:{}:{}4:DP-3[HE>]",
        name.len(),
        name,
        output.len(),
        output
    );
    let special = parse_workspace_list_v3(&[special_list.as_bytes(), numbered].concat());
    expect(
        special.len() == 2,
        "V3 workspace parser treated framed delimiters as record boundaries",
    );
    expect(
        special[0].id == u64::MAX
            && special[0].name == name
            && special[0].outputs == [output, "DP-3"],
        "V3 workspace parser corrupted delimiters, UTF8, newlines, or a uint64 id",
    );
    expect(
        special[1].id == 42,
        "V3 workspace parser lost the record after framed delimiter strings",
    );
    expect(
        workspace_label(&special[0]) == format!("Workspace {name} on monitors {output}, DP-3"),
        "workspace label altered original text",
    );
    expect(
        format_selection(&ws_selection(special[0].id), true)
            == "[SELECTION]r/workspace-id:18446744073709551615\n",
        "V3 workspace selection leaked display text or lost its restore flag",
    );
    expect(
        format_selection(&ws_selection(special[0].id), false)
            == "[SELECTION]/workspace-id:18446744073709551615\n",
        "V3 workspace selection leaked display text or added a restore flag",
    );

    let empty_fields = parse_workspace_list_v3(b"1[HN>]0:[HM>]2:0:0:[HE>]");
    expect(
        empty_fields.len() == 1
            && empty_fields[0].id == 1
            && empty_fields[0].name.is_empty()
            && empty_fields[0].outputs == ["", ""],
        "V3 workspace parser rejected zero byte lengths",
    );
    expect(
        parse_workspace_list_v3(b"").is_empty(),
        "V3 workspace parser rejected an empty list",
    );

    for invalid in ["", "-1", "+1", " 1", "1 ", "1x", "1.0", "\n1"] {
        expect(
            parse_workspace_list_v3(format!("{invalid}[HN>]1:1[HM>]0:[HE>]").as_bytes()).is_empty(),
            "V3 workspace parser accepted an invalid id",
        );
        expect(
            parse_workspace_list_v3(format!("1[HN>]{invalid}:1[HM>]0:[HE>]").as_bytes()).is_empty(),
            "V3 workspace parser accepted an invalid name length",
        );
        expect(
            parse_workspace_list_v3(format!("1[HN>]1:1[HM>]{invalid}:[HE>]").as_bytes()).is_empty(),
            "V3 workspace parser accepted an invalid output count",
        );
        expect(
            parse_workspace_list_v3(format!("1[HN>]1:1[HM>]1:{invalid}:x[HE>]").as_bytes())
                .is_empty(),
            "V3 workspace parser accepted an invalid output length",
        );
    }
    for invalid in [
        "0",
        "18446744073709551616",
        "999999999999999999999999999999999999999",
    ] {
        expect(
            parse_workspace_list_v3(format!("{invalid}[HN>]1:1[HM>]0:[HE>]").as_bytes()).is_empty(),
            "V3 workspace parser accepted a zero or overflowing id",
        );
    }
    for invalid in ["4294967295", "4294967296", "18446744073709551616"] {
        expect(
            parse_workspace_list_v3(format!("1[HN>]{invalid}:1[HM>]0:[HE>]").as_bytes()).is_empty(),
            "V3 workspace parser accepted an oversized name length",
        );
        expect(
            parse_workspace_list_v3(format!("1[HN>]1:1[HM>]{invalid}:[HE>]").as_bytes()).is_empty(),
            "V3 workspace parser accepted an oversized output count",
        );
        expect(
            parse_workspace_list_v3(format!("1[HN>]1:1[HM>]1:{invalid}:x[HE>]").as_bytes())
                .is_empty(),
            "V3 workspace parser accepted an oversized output length",
        );
    }
    for malformed in [
        "1[HN>1:1[HM>]0:[HE>]",
        "1[HN>]1:1[HM>0:[HE>]",
        "1[HN>]2:1[HM>]0:[HE>]",
        "1[HN>]0:1[HM>]0:[HE>]",
        "1[HN>]1:1[HM>]0[HE>]",
        "1[HN>]1:1[HM>]0:4:DP-3[HE>]",
        "1[HN>]1:1[HM>]1:[HE>]",
        "1[HN>]1:1[HM>]2:4:DP-3[HE>]",
        "1[HN>]1:1[HM>]1:3:DP-3[HE>]",
        "1[HN>]1:1[HM>]1:5:DP-3[HE>]",
        "1[HN>]1:1[HM>]0:[HE> ",
        "1[HN>]1:1[HM>]0:[HM>]",
        "1[HN>]1:1[HM>]0: [HE>]",
    ] {
        expect(
            parse_workspace_list_v3(malformed.as_bytes()).is_empty(),
            "V3 workspace parser accepted malformed framing or a terminator",
        );
        let prefix = parse_workspace_list_v3(&[numbered, malformed.as_bytes(), named].concat());
        expect(
            prefix.len() == 1 && prefix[0].id == 42,
            "V3 workspace parser lost valid records or continued past malformed framing",
        );
    }
    for i in 0..named.len() {
        expect(
            parse_workspace_list_v3(&named[..i]).is_empty(),
            "V3 workspace parser accepted a truncated record",
        );
    }

    let markup = WorkspaceEntry {
        id: 1,
        name: "<dev>&\"'\n\u{e9}".to_owned(),
        outputs: vec!["DP<&>\"'\r".to_owned(), "HDMI&2".to_owned()],
    };
    expect(
        escape_markup(workspace_label(&markup).as_bytes())
            == "Workspace &lt;dev&gt;&amp;&quot;&apos; \u{e9} on monitors DP&lt;&amp;&gt;&quot;&apos; , HDMI&amp;2",
        "workspace label did not escape both its name and outputs exactly once",
    );
}

#[test]
fn picker_data_main() {
    let windows = parse_window_list("4294967295[HC>]kitty[HT>]Terminal[HE>]123[HA>]broken[HC>]");
    expect(
        windows.len() == 1,
        "window parser accepted a malformed record",
    );
    expect(windows[0].id == u32::MAX, "window parser lost a uint32 id");
    expect(
        windows[0].window_class == "kitty" && windows[0].title == "Terminal",
        "window parser mixed up fields",
    );

    let outputs = parse_output_list(b"4:DP-1:-1920:0:1920:1080;6:HDMI-1:0:0:2560:1440;");
    expect(outputs.len() == 2, "output parser rejected valid records");
    expect(
        outputs[0].name == "DP-1" && outputs[0].x == -1920 && outputs[0].width == 1920,
        "output parser produced incorrect geometry",
    );
    expect(
        parse_output_list(b"20:DP-1:0:0:1:1;").is_empty(),
        "output parser accepted a truncated name",
    );

    let workspace_label_text = "dev:[HN>];\n\r[SELECTION]/workspace:99/\u{e9}";
    let workspaces = parse_workspace_list(
        format!(
            "{}:{}:18446744073709551615;4:code:1;4:code:2;",
            workspace_label_text.len(),
            workspace_label_text
        )
        .as_bytes(),
    );
    expect(
        workspaces.len() == 3,
        "workspace parser rejected length-prefixed labels or duplicate names",
    );
    expect(
        workspaces[0].name == workspace_label_text && workspaces[0].id == u64::MAX,
        "workspace parser corrupted a label or uint64 id",
    );
    expect(
        workspaces[1].name == workspaces[2].name && workspaces[1].id != workspaces[2].id,
        "workspace parser confused identity with display name",
    );
    expect(
        format_selection(&ws_selection(workspaces[0].id), true)
            == "[SELECTION]r/workspace-id:18446744073709551615\n",
        "workspace selection did not serialize only its id",
    );
    expect(
        format_selection(&ws_selection(workspaces[0].id), false)
            == "[SELECTION]/workspace-id:18446744073709551615\n",
        "workspace selection added an unwanted restore flag",
    );
    for malformed in [
        "20:dev:1;",
        "3:dev1;",
        "3:dev:1",
        "-1:dev:1;",
        "4294967296:dev:1;",
        "3:dev:;",
        "3:dev:0;",
        "3:dev:-1;",
        "3:dev:1x;",
        "3:dev:18446744073709551616;",
    ] {
        expect(
            parse_workspace_list(malformed.as_bytes()).is_empty(),
            "workspace parser accepted a malformed record",
        );
    }
    let empty_label = parse_workspace_list(b"0::3;");
    expect(
        empty_label.len() == 1 && empty_label[0].name.is_empty() && empty_label[0].id == 3,
        "workspace parser used an empty label as identity",
    );
    expect(
        format_selection(
            &Selection {
                type_: SelectionType::Workspace,
                ..Default::default()
            },
            false,
        )
        .is_empty(),
        "workspace formatter accepted an unset id",
    );

    let region = parse_region("DP-1 20 20 800 600\n", &outputs);
    expect(region.is_some(), "region parser rejected a valid region");
    let region = region.unwrap();
    expect(
        region.x == 20 && region.y == 20 && region.width == 800 && region.height == 600,
        "region parser converted coordinates incorrectly",
    );
    expect(
        parse_region("DP-1 20 20 -1 600", &outputs).is_none(),
        "region parser accepted a negative width",
    );
    expect(
        parse_region("unknown 0 0 10 10", &outputs).is_none(),
        "region parser accepted an unknown output",
    );

    let window_selection = Selection {
        type_: SelectionType::Window,
        output: String::new(),
        window_id: u32::MAX,
        ..Default::default()
    };
    expect(
        format_selection(&window_selection, true) == "[SELECTION]r/window:4294967295\n",
        "window selection was serialized incorrectly",
    );
    expect(
        escape_markup(b"<&>'\"\n") == "&lt;&amp;&gt;&apos;&quot; ",
        "markup escaping is incomplete",
    );
}
