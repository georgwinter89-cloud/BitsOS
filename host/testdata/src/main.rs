//! testdata <out.img> <MiB> <client sha256>: a data.img for a QEMU test image with full access for that client
//! (lib.rs says what and why). Run by `cargo xtask image --test-pairing`, never by hand for a real stick.
//! testdata --into <img> <byte offset> <bytes> <block size> <client sha256>: the same grant into the pool a scenario's own
//! boot made on its NVMe image's window (host/tests/lib/mcp.bash `mcp_grant_window`).
use mcp_wire::access::{Grant, MAX_S, is_client};
use std::path::Path;
use testdata::Place;

/// The grant's start lies a day back: QEMU runs the guest clock on the host's local time (`-rtc base=localtime`),
/// so the guest's Unix time stands up to a day of time zones away from the host's. It is the longest grant the
/// clock rule takes (`MAX_S`): an image made now holds for about six days.
const BACK_S: i64 = 86_400;

const USAGE: &str = "usage: testdata <out.img> <MiB> <client sha256> | testdata --into <img> <byte offset> <bytes> <512|4096> <client sha256>";

fn grant(client: &str) -> Result<Grant, String> {
    if !is_client(client) {
        return Err(format!("{client}: not a client key (64 lower-case hex digits)"));
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e| format!("the host clock: {e}"))?.as_secs();
    let set_at = i64::try_from(now).map_err(|_| "the host clock is past 2^63 s")? - BACK_S;
    Ok(Grant { client: client.to_string(), until: set_at + MAX_S, set_at, nvme: false })
}

fn run(args: &[String]) -> Result<String, String> {
    let (img, at, g, what) = match args {
        [out, mb, client] => {
            let mb: u64 = mb.parse().ok().filter(|m| (32..=4095).contains(m)).ok_or_else(|| format!("{mb}: 32 to 4095 MiB (fs-ext4 data.rs)"))?;
            let g = grant(client)?;
            testdata::make(Path::new(out), mb, &g)?;
            (out, Place::image(), g, format!("data.img: {out} ({mb} MiB)"))
        }
        [flag, img, base, len, bs, client] if flag == "--into" => {
            let base: u64 = base.parse().map_err(|_| format!("{base}: no byte offset"))?;
            let len: u64 = len.parse().map_err(|_| format!("{len}: no length in bytes"))?;
            let bs: u32 = bs.parse().ok().filter(|b| [512, 4096].contains(b)).ok_or_else(|| format!("{bs}: 512 or 4096"))?;
            let at = Place { base, len: Some(len), bs };
            let g = grant(client)?;
            testdata::add_grant(Path::new(img), at, &g)?;
            (img, at, g, format!("the pool in {img} at byte {base}"))
        }
        _ => return Err(String::from(USAGE)),
    };
    let k = testdata::read_back(Path::new(img), at)?;
    if k.grants != [g.clone()] || k.bad_lines != 0 {
        return Err(format!("{img}: the grants file reads back as {:?} ({} bad lines)", k.grants, k.bad_lines));
    }
    Ok(format!("{what}: full access for {} until {} (unix)", mcp_wire::access::fp_short(&g.client), g.until))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(line) => println!("{line}"),
        Err(e) => {
            eprintln!("testdata: {e}");
            std::process::exit(1);
        }
    }
}
