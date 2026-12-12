//! A program window's service: a `.desktop` file with `X-BitsOS-Window` may name `X-BitsOS-Serve`, the arguments its
//! `TryExec` program runs with as the session's service (a stick program directly, a package's through bitsrun in
//! its own view, as its window's program starts). bitscomp starts each once per session, when the library first
//! shows it, as the session's uid 1000 only, and keeps it as it keeps the benchmark runner (bench_serve's keeper:
//! exit 1 is "another one runs", not restarted; any other end restarts after a wait that doubles up to a minute;
//! it ends with bitscomp). There is one way to start one: this. One service per window id: two entries naming one
//! window (the stick's and a package's, or two files of one package) would both work on its data folder, so the
//! first in the index starts and the other is logged and not started.

use std::collections::{HashMap, HashSet};

use crate::state::App;

/// One service to start: window id, program, arguments.
pub type Want = (String, String, Vec<String>);

/// The services the index names that do not run yet, and a line for each entry whose window id an earlier entry's
/// service has already.
pub fn wanted(ix: &crate::library::Index, running: &HashSet<String>) -> (Vec<Want>, Vec<String>) {
    let (mut start, mut twice) = (Vec::new(), Vec::new());
    let mut first: HashMap<&str, (&str, &str)> = HashMap::new();
    for e in &ix.entries {
        let Some(w) = e.window.as_ref().filter(|w| !running.contains(&w.id)) else { continue };
        let Some((exe, args)) = w.serve.split_first() else { continue };
        match first.get(w.id.as_str()) {
            Some((entry, program)) => twice.push(format!("window={} entry={} program={} beside={entry} beside_program={}", w.id, e.id, svcevents::q(w.program.shown()), svcevents::q(program))),
            None => {
                first.insert(&w.id, (&e.id, w.program.shown()));
                start.push((w.id.clone(), exe.clone(), args.to_vec()));
            }
        }
    }
    (start, twice)
}

impl App {
    /// Starts the services of the library's program windows that are not running yet (after each new index), when
    /// bitscomp runs as `euid` 1000; each is asked for once per session, also when it did not start.
    pub fn pwin_serve(&mut self, euid: u32) {
        let (start, twice) = wanted(&self.library, &self.pwin.serving);
        for line in twice {
            crate::report::warn("prog.service_twice", &line);
        }
        for (id, exe, args) in start {
            self.pwin.serving.insert(id.clone());
            if let Err(e) = crate::bench_serve::keeper(euid, &id, exe.clone().into(), args, &self.socket_name) {
                crate::report::error("prog.service_unstarted", format!("id={id} exe={exe} {e}"));
            }
        }
    }
}
