//! The `bitseject` command.
#![forbid(unsafe_code)]

use std::path::Path;
use std::process::exit;

const USAGE: &str = "usage: bitseject COMMAND
  serve        the service init starts (root): ejects a stick below /media for the file view alone
  ask PATH     asks the service to eject the stick at PATH and prints its answer (only the file view is served:
               anyone else hears why not)";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["serve"] => exit(bitseject::serve::serve()),
        ["ask", path] => match bitseject::client::ask(Path::new(path)) {
            Ok(a) => {
                println!("{}", a.text);
                exit(if a.ok { 0 } else { 1 })
            }
            Err(e) => {
                eprintln!("bitseject: {e}");
                exit(2)
            }
        },
        _ => {
            eprintln!("{USAGE}");
            exit(2)
        }
    }
}
