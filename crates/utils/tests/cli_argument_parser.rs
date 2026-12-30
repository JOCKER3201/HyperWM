// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The description is not printed; the same text is compared below.

use hyperwm_utils::cli::ArgumentParser;

const DESC_TEST: &str = r#"┏ My description
┣━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━┓
┣ --hello                  -h          | Says hello                              ┃
┣ --hello2                             | Says hello 2                            ┃
┣ --value                  -v [float]  | Sets a valueeeeeee                      ┃
┣ --longlonglonglongintopt -l [int]    | Long long                               ┃
┃                                        maaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa┃
┃                                        aaaaaaaaaaan maaan man maaan man maaan  ┃
┃                                        man maaan man                           ┃
┗━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━┛
"#;

const LONG_DESC: &str = "Long long maaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaan maaan man maaan man maaan man maaan man";

#[test]
fn cli_argument_parser() {
    let argv = ["app", "--hello", "--value", "0.2"];

    let mut parser = ArgumentParser::new(&argv);

    assert!(
        parser
            .register_bool_option("hello", "h", "Says hello")
            .is_ok()
    );
    assert!(
        parser
            .register_bool_option("hello2", "", "Says hello 2")
            .is_ok()
    );
    assert!(
        parser
            .register_float_option("value", "v", "Sets a valueeeeeee")
            .is_ok()
    );
    assert!(
        parser
            .register_int_option("longlonglonglongintopt", "l", LONG_DESC)
            .is_ok()
    );

    let result = parser.parse();

    assert!(result.is_ok());

    if let Err(e) = &result {
        println!("Error: {e}");
    }

    assert!(parser.get_bool("hello").unwrap_or(false));
    assert!(!parser.get_bool("hello2").unwrap_or(false));
    assert_eq!(parser.get_float("value").unwrap_or(0.0), 0.2_f32);

    assert_eq!(parser.get_description("My description", None), DESC_TEST);

    let mut parser2 = ArgumentParser::new(&argv);

    assert!(
        parser2
            .register_bool_option("hello2", "e", "Says hello 2")
            .is_ok()
    );
    assert!(
        parser2
            .register_float_option("value", "v", "Sets a valueeeeeee")
            .is_ok()
    );
    assert!(
        parser2
            .register_int_option("longlonglonglongintopt", "l", LONG_DESC)
            .is_ok()
    );
    assert!(
        parser2
            .register_float_option("value2", "", "Sets a valueeeeeee 2")
            .is_ok()
    );
    assert!(
        parser2
            .register_float_option("", "a", "Sets a valueeeeeee 2")
            .is_err()
    );

    let result2 = parser2.parse();

    assert!(result2.is_err());

    let argv3 = ["app", "--hello", "--value"];

    let mut parser3 = ArgumentParser::new(&argv3);

    assert!(
        parser3
            .register_bool_option("hello2", "e", "Says hello 2")
            .is_ok()
    );
    assert!(
        parser3
            .register_float_option("value", "v", "Sets a valueeeeeee")
            .is_ok()
    );
    assert!(
        parser3
            .register_int_option("longlonglonglongintopt", "l", LONG_DESC)
            .is_ok()
    );

    let result3 = parser3.parse();

    assert!(result3.is_err());

    let argv4 = ["app", "--value", "hi", "-w", "2"];

    let mut parser4 = ArgumentParser::new(&argv4);

    assert!(
        parser4
            .register_string_option("value", "v", "Sets a valueeeeeee")
            .is_ok()
    );
    assert!(
        parser4
            .register_int_option("value2", "w", "Sets a valueeeeeee 2")
            .is_ok()
    );

    let result4 = parser4.parse();

    assert!(result4.is_ok());

    assert_eq!(parser4.get_string("value").unwrap_or(""), "hi");
    assert_eq!(parser4.get_int("value2").unwrap_or(0), 2);

    let argv5 = ["app", "e"];

    let mut parser5 = ArgumentParser::new(&argv5);

    assert!(
        parser5
            .register_string_option("value", "v", "Sets a valueeeeeee")
            .is_ok()
    );
    assert!(
        parser5
            .register_string_option("value2", "w", "Sets a valueeeeeee 2")
            .is_ok()
    );

    let result5 = parser5.parse();

    assert!(result5.is_err());

    let mut parser6 = ArgumentParser::new(&argv5);

    assert!(
        parser6
            .register_string_option("aa", "v", "Sets a valueeeeeee")
            .is_ok()
    );
    assert!(
        parser6
            .register_string_option("aa", "w", "Sets a valueeeeeee 2")
            .is_err()
    );
    assert!(
        parser6
            .register_string_option("bb", "b", "Sets a valueeeeeee")
            .is_ok()
    );
    assert!(
        parser6
            .register_string_option("cc", "b", "Sets a valueeeeeee 2")
            .is_err()
    );
}

const DESC_POSITIONAL_TEST: &str = r#"┏ My description
┣━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━┓
┣ --hello -h   | Says hello              ┃
┣ <files>      | What to open            ┃
┗━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━┛
"#;

#[test]
fn cli_positional_args_are_rejected_by_default() {
    let argv = ["app", "file.png"];

    let mut parser = ArgumentParser::new(&argv);

    assert!(parser.parse().is_err());
}

#[test]
fn cli_positional_args() {
    let argv = ["app", "a.png", "--value", "hi", "-b", "b.png"];

    let mut parser = ArgumentParser::new(&argv);

    assert!(
        parser
            .register_string_option("value", "v", "Sets a value")
            .is_ok()
    );
    assert!(
        parser
            .register_bool_option("bool", "b", "Sets a bool")
            .is_ok()
    );
    assert!(
        parser
            .register_positional_args("files", "What to open")
            .is_ok()
    );
    assert!(
        parser
            .register_positional_args("files", "What to open")
            .is_err()
    );

    assert!(parser.parse().is_ok());

    // the value of --value isn't one
    assert_eq!(parser.get_string("value").unwrap_or(""), "hi");
    assert!(parser.get_bool("bool").unwrap_or(false));
    assert_eq!(parser.get_positional_args(), ["a.png", "b.png"]);
}

#[test]
fn cli_positional_args_description() {
    let argv = ["app"];

    let mut parser = ArgumentParser::new(&argv);

    assert!(
        parser
            .register_bool_option("hello", "h", "Says hello")
            .is_ok()
    );
    assert!(
        parser
            .register_positional_args("files", "What to open")
            .is_ok()
    );
    assert!(parser.register_positional_args("", "What to open").is_err());

    assert_eq!(
        parser.get_description("My description", Some(40)),
        DESC_POSITIONAL_TEST
    );
}

#[test]
fn cli_positional_args_after_dashes() {
    let argv = ["app", "-b", "--", "-b", "--", "a.png"];

    let mut parser = ArgumentParser::new(&argv);

    assert!(
        parser
            .register_bool_option("bool", "b", "Sets a bool")
            .is_ok()
    );
    assert!(
        parser
            .register_positional_args("files", "What to open")
            .is_ok()
    );

    assert!(parser.parse().is_ok());
    assert_eq!(parser.get_positional_args(), ["-b", "--", "a.png"]);

    let mut parser2 = ArgumentParser::new(&argv);

    assert!(
        parser2
            .register_bool_option("bool", "b", "Sets a bool")
            .is_ok()
    );

    assert!(parser2.parse().is_err());
}
