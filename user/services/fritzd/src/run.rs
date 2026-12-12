//! The one loop that owns fritzd's state: requests from the socket, settings changes, SIGTERM and the timers
//! (`Core::tick`), one at a time. Every change of the state goes to every watch, and so does the state after every
//! change of the settings, also when it stayed the same: a login typed while no TV is chosen leaves the state as it
//! was, and the settings page asks its devices and probe again on that line (after fritzd took the new login).

use crate::core::{Core, Now};
use crate::proto::{self, Request};
use crate::serve::Msg;
use mcpreg::Json;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};

/// The answer line of one request.
pub fn answer(core: &mut Core, req: &Request, now: Now) -> String {
    let state = |c: &Core| proto::ok(vec![("state", c.state().json())]);
    match req {
        Request::Block => core.block(now).map_or_else(|e| proto::error(&e), |()| state(core)),
        Request::Free(until) => core.free(*until, now).map_or_else(|e| proto::error(&e), |()| state(core)),
        Request::Devices => core.devices().map_or_else(|e| proto::error(&e), |d| proto::devices(&d)),
        Request::Probe => core.probe().map_or_else(
            |e| proto::error(&e),
            |(model, os, may, cert)| {
                proto::ok(vec![
                    ("model", Json::str(&model)),
                    ("os", Json::str(&os)),
                    ("may_change", Json::Bool(may)),
                    ("cert_sha256", Json::str(&cert)),
                ])
            },
        ),
        Request::Looking => {
            core.looking(now);
            proto::ok(Vec::new())
        }
        Request::Trust => {
            core.trust(now).map_or_else(|e| proto::error(&e), |cert| proto::ok(vec![("cert_sha256", Json::str(&cert))]))
        }
    }
}

/// Runs until SIGTERM (`Msg::Term`) or until every sender is gone; `settings` reads the settings anew.
pub fn run(mut core: Core, rx: Receiver<Msg>, settings: &dyn Fn() -> crate::core::Config) {
    let mut watchers: Vec<Sender<String>> = Vec::new();
    let mut shown = core.state().clone();
    loop {
        let msg = rx.recv_timeout(core.wait(Now::real()));
        let now = Now::real();
        let mut settings_taken = false;
        match msg {
            Ok(Msg::Req(r, reply)) => {
                let a = answer(&mut core, &r, now);
                // A connection that went before its answer needs none.
                if reply.send(a).is_err() {}
            }
            Ok(Msg::Watch(tx)) => {
                if tx.send(core.state().line()).is_ok() {
                    watchers.push(tx);
                }
            }
            Ok(Msg::Settings) => settings_taken = core.set_config(settings(), now),
            Ok(Msg::Term) => {
                core.shutdown(now);
                return;
            }
            Err(RecvTimeoutError::Timeout) => core.tick(now),
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if *core.state() != shown || settings_taken {
            shown = core.state().clone();
            let line = shown.line();
            watchers.retain(|w| w.send(line.clone()).is_ok());
        }
    }
}
