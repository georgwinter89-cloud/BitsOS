//! The line-by-line comparison of the Rust side's log with the JS oracle's (the `*_js` tests that run whole
//! scenario logs): the first differing line names its scenario and the four Rust lines before it.

/// Every line equal, then the same count.
pub fn compare(ours: &[String], js: &[String]) {
    let mut scen = String::new();
    for (i, (a, j)) in ours.iter().zip(js).enumerate() {
        if j.starts_with("## ") {
            scen = j.clone();
        }
        assert_eq!(
            a,
            j,
            "line {} ({scen}) differs: Rust {a:?}, JS {j:?}\n  Rust before: {:?}",
            i + 1,
            &ours[i.saturating_sub(4)..i]
        );
    }
    assert_eq!(ours.len(), js.len(), "line count (Rust vs JS)");
}
