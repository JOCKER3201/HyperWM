//! String helpers: argument lists, numeric parsing, UTF-8 handling and `stoi`
//! (the numeric parsing rules of docs/CONVENTIONS.md section 7).

pub mod const_var_list;
pub mod numeric;
pub mod stoi;
#[allow(clippy::module_inception)]
pub mod string;
pub mod utf8;
pub mod var_list;
pub mod var_list2;

pub use const_var_list::ConstVarList;
pub use numeric::{Numeric, NumericParseResult, str_to_number};
pub use stoi::{
    StoError, stod, stof, stoi, stoi_base, stol, stol_base, stoll, stoll_base, stoul, stoul_base,
    stoull, stoull_base,
};
pub use string::{is_number, is_number2, replace_in_string, trim, trim_string, truthy};
pub use var_list::VarList;
pub use var_list2::VarList2;
