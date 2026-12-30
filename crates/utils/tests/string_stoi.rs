// HyperWM tests of the `std::stoi`/`stof`/`stol` semantics
// (docs/CONVENTIONS.md section 7).

use hyperwm_utils::string::{
    StoError, stod, stof, stoi, stoi_base, stol, stoll, stoul, stoull, stoull_base,
};

#[test]
fn stoi_prefix_and_whitespace() {
    assert_eq!(stoi("42"), Ok(42));
    assert_eq!(stoi("  \t-17abc"), Ok(-17));
    assert_eq!(stoi("+5"), Ok(5));
    assert_eq!(stoi("12.9"), Ok(12));
    assert_eq!(stol("9000000000"), Ok(9_000_000_000));
    assert_eq!(stoll("-9"), Ok(-9));
}

#[test]
fn stoi_errors() {
    assert_eq!(stoi(""), Err(StoError::InvalidArgument));
    assert_eq!(stoi("abc"), Err(StoError::InvalidArgument));
    assert_eq!(stoi("-"), Err(StoError::InvalidArgument));
    assert_eq!(stoi("2147483648"), Err(StoError::OutOfRange));
    assert_eq!(stoi("-2147483649"), Err(StoError::OutOfRange));
    assert_eq!(stoi("-2147483648"), Ok(i32::MIN));
    assert_eq!(stol("99999999999999999999"), Err(StoError::OutOfRange));
}

#[test]
fn stoi_bases() {
    assert_eq!(stoi_base("ff", 16), Ok(255));
    assert_eq!(stoi_base("0xff", 16), Ok(255));
    assert_eq!(stoi_base("0x1f", 0), Ok(31));
    assert_eq!(stoi_base("017", 0), Ok(15));
    assert_eq!(stoull_base("DEADBEEF", 16), Ok(0xDEADBEEF));
    assert_eq!(stoull("18446744073709551615"), Ok(u64::MAX));
    assert_eq!(stoull("18446744073709551616"), Err(StoError::OutOfRange));
    // strtoull negates modulo 2^64
    assert_eq!(stoul("-1"), Ok(u64::MAX));
}

#[test]
fn stof_semantics() {
    assert_eq!(stof("0.2"), Ok(0.2_f32));
    assert_eq!(stof("  -1.5e2xyz"), Ok(-150.0));
    assert_eq!(stof("+3"), Ok(3.0));
    assert_eq!(stod("1e"), Ok(1.0));
    assert_eq!(stof("x"), Err(StoError::InvalidArgument));
    assert_eq!(stof("+-3"), Err(StoError::InvalidArgument));
    assert_eq!(stof("1e99"), Err(StoError::OutOfRange));
    assert_eq!(stod("1e99"), Ok(1e99));
}
