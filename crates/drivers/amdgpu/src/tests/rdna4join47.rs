//! Wave 47 (IN) on the host: the boot's call sites the post-integration check names (CONTRACTS 7a), read from the
//! sources as the GD guard reads them, and who holds gopfb's flip slot as the round's view says it.

use crate::rdna4::cardflip::holder_of;
use crate::rdna4::flipoff::ENGINE;
use super::rdna4bootwire::Engine;
use std::string::String;
use std::vec::Vec;

fn source(rel: &str) -> String {
    let p = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(rel);
    let text = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    text.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n")
}

/// Each call, in the file that makes it, outside comments, in the order given.
#[test]
fn the_boot_calls_the_cards_start_and_each_of_its_steps() {
    let calls: [(&str, &[&str]); 9] = [
        ("../../../kernel/src/main.rs", &["amdgpu::hw::boot::start("]),
        ("src/hw/boot.rs", &["crate::rdna4::livecardboot::start("]),
        ("src/rdna4/livecardboot.rs", &["cardrt::make(", "cardhang::watch(", "cardnode::start(", "cardflip::attach(", "consoleslot::take(self.0, super::cardflip::install)"]),
        ("src/rdna4/cardup.rs", &["s.runtime()", "cardrt::register(", "s.watch()", "s.node(", "s.flip("]),
        ("src/rdna4/jobstart.rs", &["s.table.register(", "half.spawn()"]),
        ("src/rdna4/jobround.rs", &["self.hang.lost("]),
        ("src/rdna4/cardhang.rs", &["show.shut()", "show.console(CONSOLE_LINE)", "show.picture()", "hang.wait_lost()", "shown(card, show)"]),
        // The round's picture and flip view reach the boot's pair only through the hang's door.
        ("src/tools_round.rs", &["Claim::take(dev.key)", "let gate = || flipoff::ENGINE.enter();", "cardpicture::show(s, &base, &pat, &hold, &gate)", "Claim::take(dev.key)"]),
        ("src/rdna4/roundlive.rs", &["super::flipoff::ENGINE.enter()", "assemble(kept, node, &Live(dev))"]),
    ];
    for (file, want) in calls {
        let text = source(file);
        let mut at = 0;
        for w in want {
            let i = text[at..].find(w).unwrap_or_else(|| panic!("{file}: no {w} after the call before it"));
            at += i + w.len();
        }
    }
}

/// gopfb's slot holds what `install` puts there, and the round's view names it by that same engine.
#[test]
fn the_rounds_slot_view_knows_the_engine_the_card_installs() {
    let text = source("src/rdna4/cardflip.rs");
    assert!(text.contains("gopfb::fbdev::flip::install(&super::flipoff::ENGINE)") && text.contains("holder_of(gopfb::fbdev::flip::get(), &super::flipoff::ENGINE)"), "install and holder name different engines");
    assert_eq!(holder_of(Some(&ENGINE), &ENGINE), "the RX 9070 XT's flip holds gopfb's slot");
    assert_eq!(holder_of(None, &ENGINE), "no flip engine holds gopfb's slot");
    assert_eq!(holder_of(Some(&Engine), &ENGINE), "another flip engine (the 780M's) holds gopfb's slot");
}
