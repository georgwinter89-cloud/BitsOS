//! The public release key file (`keys/release.pub`): blank and `#` lines, then one line, 64 hex digits or the
//! word `none` (a build without a release key). build.rs compiles it into BitsOS and `bitsupdate verify` checks
//! with it, so both read the file through this one parser: a file that says anything else is refused, never
//! taken as "no key" or cut to a key.

/// The key a key file's text holds: `Some` for 64 hex digits, `None` for the word none, else why not.
pub fn parse(text: &str) -> Result<Option<[u8; 32]>, String> {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#'));
    let Some(line) = lines.next() else {
        return Err("no key line: write the key's 64 hex digits, or the word none for a build without a release key".into());
    };
    if let Some(more) = lines.next() {
        return Err(format!("one key line only, then {more:?}"));
    }
    if line == "none" {
        return Ok(None);
    }
    // Either case: `bitsupdate keygen` writes lowercase, a key typed by hand may not be.
    match line.chars().map(|c| c.to_digit(16).map(|d| d as u8)).collect::<Option<Vec<u8>>>() {
        Some(d) if d.len() == 64 => Ok(Some(std::array::from_fn(|i| d[2 * i] << 4 | d[2 * i + 1]))),
        _ => Err(format!("the key is exactly 64 hex digits (or the word none), got {line:?}")),
    }
}

#[cfg(test)]
mod tests {
    use super::parse;

    const KEY: &str = "ee18b873eb0309dd95e7e170b3bf2dc495b4b99b85e922aef37eea299b675fb8";

    #[test]
    fn the_key_of_the_file_in_git_and_of_keygen() {
        let file = include_str!("../keys/release.pub");
        let k = parse(file).unwrap().unwrap();
        assert_eq!(crate::manifest::hex(&k), KEY);
        assert_eq!(parse(&crate::sig::public_file(&k)), Ok(Some(k)));
        assert_eq!(parse(&format!("\n# a\n\n  {}  \n\n", KEY.to_ascii_uppercase())), Ok(Some(k)), "either case, blank lines");
    }

    #[test]
    fn none_only_when_it_is_written() {
        assert_eq!(parse("# no key yet\nnone\n"), Ok(None));
        for t in ["", "\n\n", "# The desk's release key\n# only comments\n"] {
            assert!(parse(t).is_err_and(|e| e.starts_with("no key line")), "{t:?}");
        }
        assert!(parse("None\n").is_err() && parse("none none\n").is_err());
    }

    #[test]
    fn a_line_that_is_not_exactly_64_hex_digits_is_refused() {
        let bad = [
            KEY[..63].to_string(),
            format!("{KEY}a"),
            format!("{KEY}ab"),
            format!("{KEY}zz"),
            format!("+f{}", &KEY[2..]),
            format!("{}g", &KEY[..63]),
            format!("{}ä{}", &KEY[..30], &KEY[32..]),
            format!("{} {}", &KEY[..32], &KEY[32..]),
            format!("0x{}", &KEY[2..]),
        ];
        for l in &bad {
            assert!(parse(&format!("# key\n{l}\n")).is_err_and(|e| e.contains("exactly 64 hex digits")), "{l:?}");
        }
        assert!(parse(&format!("{KEY}\n{KEY}\n")).is_err_and(|e| e.starts_with("one key line only")));
        assert!(parse(&format!("none\n{KEY}\n")).is_err());
    }
}
