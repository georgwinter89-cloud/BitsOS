//! `progwin-demo`: opens its program window and echoes what happens in it (src/lib.rs).

fn main() {
    let r = progwin::Client::connect(progwin_demo::WINDOW).and_then(|mut c| progwin_demo::run(&mut c, &mut std::io::stdout()));
    if let Err(why) = r {
        eprintln!("progwin-demo: {why}");
        std::process::exit(1);
    }
}
