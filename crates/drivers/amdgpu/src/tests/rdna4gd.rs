//! Wave 46 (GD) on the host: the checks the ktests `gx.rdna4.gd.*` make on the fake card (`ktests_rdna4gd`,
//! `ktests_rdna4gdvm`, `ktests_rdna4gdnode`, `ktests_rdna4gdneg`), and what only the host checks: of the driver's own files only the boot's
//! last step starts the card's node (wave 47 wired it).

use crate::ktests_rdna4gd as k;

#[test]
fn info_answers_as_linux_did_on_this_card() {
    k::info_as_linux().unwrap();
}

#[test]
fn gem_objects_land_where_their_flags_say() {
    k::gem_flags().unwrap();
}

#[test]
fn gem_va_maps_walk_as_gfx12_must_and_a_job_reaches_them() {
    crate::ktests_rdna4gdvm::va_maps().unwrap();
}

#[test]
fn a_vm_keeps_what_its_jobs_reach_and_breaks_on_a_lost_store() {
    crate::ktests_rdna4gdvm::lifetimes().unwrap();
}

#[test]
fn a_cs_reaches_the_job_half_and_a_lost_card_takes_none() {
    crate::ktests_rdna4gdnode::submit().unwrap();
}

#[test]
fn dma_bufs_round_trip_and_bar0_pages_map_as_vram() {
    crate::ktests_rdna4gdnode::dma_bufs().unwrap();
}

#[test]
fn the_node_registers_with_linuxs_identity_and_goes_again() {
    crate::ktests_rdna4gdnode::node().unwrap();
}

#[test]
fn the_proof_passes_and_gives_everything_back() {
    crate::ktests_rdna4gdnode::proof().unwrap();
}

#[test]
fn fw_version_answers_linuxs_whole_table() {
    crate::ktests_rdna4gdneg::fw_table().unwrap();
}

#[test]
fn facts_of_a_chain_that_stopped_are_refused() {
    crate::ktests_rdna4gdneg::facts_refused().unwrap();
}

#[test]
fn bar0_pages_outside_the_clients_objects_are_refused() {
    crate::ktests_rdna4gdneg::vram_refused().unwrap();
}

#[test]
fn a_lost_card_is_neither_read_nor_asked() {
    crate::ktests_rdna4gdneg::lost_quiet().unwrap();
}

#[test]
fn a_metrics_read_serves_one_millisecond() {
    crate::ktests_rdna4gdneg::metrics_cache().unwrap();
}

#[test]
fn the_proof_fails_on_what_stays_behind() {
    crate::ktests_rdna4gdneg::proof_leaks().unwrap();
}

/// Wave 47 wired the node (plan/CONTRACTS.md 7a): of the driver's own files only the boot's last step on the card
/// (`livecardboot`) calls `cardnode::start`, and nothing but the node's own file makes its slot or runs the proof;
/// the ktests' rigs do both on the fake card.
#[test]
fn only_the_boot_starts_the_cards_node() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut stack = std::vec![root];
    let mut starters = std::vec::Vec::new();
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            let name = std::string::String::from(p.file_name().and_then(|n| n.to_str()).unwrap_or(""));
            if p.is_dir() {
                if name != "tests" {
                    stack.push(p);
                }
            } else if name.ends_with(".rs") && !name.starts_with("ktests_") && name != "cardnode.rs" {
                let text = std::fs::read_to_string(&p).unwrap();
                let text = text.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<std::vec::Vec<_>>().join("\n");
                for word in ["cardnode::of", "CardNode::default", "cardcheck::run"] {
                    assert!(!text.contains(word), "{} calls {word}", p.display());
                }
                if text.contains("cardnode::start") {
                    starters.push(name);
                }
            }
        }
    }
    assert_eq!(starters, ["livecardboot.rs"], "who starts the card's node");
}
