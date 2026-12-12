use crate::emit::{BLOCKS, Block};
use crate::parse::{self, Kind};

const OFFSET: &str = "#ifndef _mini_OFFSET_HEADER\n#define _mini_OFFSET_HEADER\n// addressBlock: a\n#define regFOO   0x0080\n#define regFOO_BASE_IDX   1\n#define mmBAR 0x12\n#define mmBAR_BASE_IDX 0\n#define ixIDX 0x7\n#define cfgVENDOR_ID 0x0000\n#endif\n";
const MASK: &str = "#define _mini_SH_MASK_HEADER\n//FOO\n#define FOO__A__SHIFT 0x0\n#define FOO__B__X__SHIFT 0x4\n#define FOO__A_MASK 0x0000000FL\n#define FOO__B__X_MASK 0x000000F0L\n#define NOBODY__Z__SHIFT 0x0\n#define NOBODY__Z_MASK 0x1L\n";

#[test]
fn a_block_is_parsed_and_rendered() {
    let mut regs = parse::offsets(OFFSET, &[], &[], &[]).unwrap();
    assert_eq!(regs.iter().map(|r| (r.name.as_str(), r.kind, r.offset, r.base_idx)).collect::<Vec<_>>(), [
        ("FOO", Kind::Mmio, 0x80, Some(1)),
        ("BAR", Kind::Mmio, 0x12, Some(0)),
        ("IDX", Kind::Indirect, 7, None),
        ("VENDOR_ID", Kind::Config, 0, None),
    ]);
    let (orphans, halves) = parse::fields(MASK, &mut regs, &[]).unwrap();
    assert_eq!(orphans, ["NOBODY__Z__SHIFT", "NOBODY__Z_MASK"]);
    assert!(halves.is_empty());
    assert_eq!(regs[0].fields.iter().map(|f| (f.name.as_str(), f.shift, f.mask)).collect::<Vec<_>>(), [("A", 0, 0xF), ("B__X", 4, 0xF0)]);
    let (text, c) = crate::generate(&Block { name: "mini", dir: "mini", headerless: &[], wide: &[], stray: &[], doubled: &[] }, OFFSET, MASK).unwrap();
    assert_eq!((c.mmio, c.indirect, c.config, c.fields), (2, 1, 1, 2));
    for line in [
        "use crate::{Cfg, Field, Ix, Reg};",
        "pub const FOO: Reg = Reg::new(\"FOO\", 1, 0x0080);",
        "pub static REGS: [Reg; 2] = [",
        "    pub const IDX: Ix = Ix::new(\"IDX\", 0x0007);",
        "    pub const VENDOR_ID: Cfg = Cfg::new(\"VENDOR_ID\", 0x0000);",
        "    pub const FOO__B__X: Field = Field::new(4, 0x000000f0);",
        "// 2 mask defines name no register",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }
}

#[test]
fn what_is_not_understood_is_refused() {
    let no = |text: &str, part: &str| {
        let e = parse::offsets(text, &[], &[], &[]).unwrap_err();
        assert!(e.contains(part), "{e}");
    };
    no("#define regA 0x1\n", "no BASE_IDX");
    no("#define regA 0x1\n#define regA_BASE_IDX 0\n#define regA 0x2\n", "twice");
    no("#define regA 0x1 0x2\n", "unexpected define");
    no("#define fooA 0x1\n", "unknown prefix");
    no("#define regA 0x1\n#define regA_BASE_IDX 9\n", "BASE_IDX");
    assert_eq!(parse::offsets("#define regA 0x1\n#define regB 0x2\n#define regB_BASE_IDX 1\n", &["A"], &[], &[]).unwrap().len(), 1, "a listed one is left out");
    assert!(parse::offsets("#define regA 0x1\n#define regA_BASE_IDX 0\n", &["A"], &[], &[]).unwrap_err().contains("correct the list"));
    assert_eq!(parse::offsets("#define regB_BASE_IDX 1\n", &[], &["regB_BASE_IDX"], &[]).unwrap().len(), 0, "a stray define is skipped");
    assert!(parse::offsets("", &[], &["regB_BASE_IDX"], &[]).unwrap_err().contains("stray"));
    let mut regs = parse::offsets("#define regA 0x1\n#define regA_BASE_IDX 0\n", &[], &[], &[]).unwrap();
    assert_eq!(parse::fields("#define A__F__SHIFT 0x0\n", &mut regs.clone(), &[]).unwrap().1, ["A__F"], "half a field is left out and named");
    assert!(parse::fields("#define A__F__SHIFT 0x4\n#define A__F_MASK 0x3L\n", &mut regs.clone(), &[]).unwrap_err().contains("does not fit"));
    assert!(parse::fields("#define A__F 0x4\n", &mut regs.clone(), &[]).unwrap_err().contains("neither"));
    let wide = "#define A__F__SHIFT 0x8\n#define A__F_MASK 0xFFFFFFFFFFFFFF00L\n";
    assert!(parse::fields(wide, &mut regs.clone(), &[]).unwrap_err().contains("32 bits"));
    assert!(parse::fields(wide, &mut regs, &["A"]).unwrap().0.is_empty());
    assert!(regs[0].fields.is_empty(), "a listed 64-bit register keeps no field");
}

/// offset.h:43 writes a BASE_IDX's value twice: taken only for the listed define and only with both values equal.
#[test]
fn a_value_written_twice_is_taken_only_where_declared() {
    let twice = "#define regA 0x1\n#define regA_BASE_IDX 1 1\n";
    let doubled = ["regA_BASE_IDX"];
    let regs = parse::offsets(twice, &[], &[], &doubled).unwrap();
    assert_eq!(regs.iter().map(|r| (r.name.as_str(), r.offset, r.base_idx)).collect::<Vec<_>>(), [("A", 1, Some(1))]);
    assert!(parse::offsets(twice, &[], &[], &[]).unwrap_err().contains("unexpected define"), "not declared: refused");
    let differ = "#define regA 0x1\n#define regA_BASE_IDX 1 2\n";
    assert!(parse::offsets(differ, &[], &[], &doubled).unwrap_err().contains("unexpected define"), "two different values: refused");
    let once = "#define regA 0x1\n#define regA_BASE_IDX 1\n";
    assert!(parse::offsets(once, &[], &[], &doubled).unwrap_err().contains("correct the list"), "a declared quirk that is gone");
    assert!(parse::offsets("#define regA 0x1 0x1\n#define regA_BASE_IDX 1 1\n", &[], &[], &doubled).unwrap_err().contains("unexpected define"), "another define");
}

#[test]
fn the_block_list_is_piece_16s() {
    assert_eq!(BLOCKS.iter().map(|b| (b.name, b.dir)).collect::<Vec<_>>(), [("dcn_4_1_0", "dcn")]);
    assert_eq!(BLOCKS[0].doubled, ["regPHYPLLE_PIXCLK_RESYNC_CNTL_BASE_IDX"]);
}

/// The real headers, generated twice: the same text, and the counts the crate's header says.
#[test]
fn the_real_headers_give_the_same_file_twice() {
    let dir = std::path::PathBuf::from(std::env::var_os("LINUX_REF").unwrap_or_else(|| "/var/tmp/claude-v2/ref/linux-7.3.1".into())).join(crate::ASIC_REG).join("dcn");
    let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap_or_else(|e| panic!("{}: {e} (the reference tree is needed: set LINUX_REF)", dir.join(f).display()));
    let (o, m) = (read("dcn_4_1_0_offset.h"), read("dcn_4_1_0_sh_mask.h"));
    let (a, c) = crate::generate(&BLOCKS[0], &o, &m).unwrap();
    let (b, _) = crate::generate(&BLOCKS[0], &o, &m).unwrap();
    assert_eq!(a, b);
    assert_eq!((c.mmio, c.indirect, c.config), (7080, 1194, 0));
    let on_disk = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../crates/dcn401-regs/src/generated/dcn_4_1_0.rs")).unwrap();
    assert!(a == on_disk, "crates/dcn401-regs is out of date: cargo run -p dcn401-gen");
}
