//! How the rfk tests print values the way the JS oracle's log does.

pub fn h(v: u32) -> String {
    format!("{v:#x}")
}
pub fn b01(v: bool) -> &'static str {
    if v { "1" } else { "0" }
}
pub fn l(a: &[u32]) -> String {
    a.iter().map(|&v| h(v)).collect::<Vec<_>>().join(",")
}
pub fn lb(a: &[bool]) -> String {
    a.iter().map(|&v| b01(v)).collect::<Vec<_>>().join(",")
}
pub fn ll<const N: usize>(a: &[[u32; N]]) -> String {
    a.iter().map(|x| l(x)).collect::<Vec<_>>().join(";")
}
