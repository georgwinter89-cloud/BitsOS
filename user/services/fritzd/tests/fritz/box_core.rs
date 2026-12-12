//! The core against the fake box: login, pin, block and free read back, the box gone and back, the TV by its MAC,
//! the settings page's lists, and no contact before the box user is set.

use crate::certs::{certs, hash};
use crate::common::*;
use fritzd::core::{Config, POLL, POLL_FAST};
use fritzd::error::BoxError;
use std::time::Duration;

/// The digest login with the right password reads the TV's state; with a wrong one the box refuses it and the
/// state says so in plain German (nothing is guessed).
#[test]
fn the_digest_login_right_and_wrong() {
    let fake = fake();
    let c = Clock::new();
    let (core, _) = start(&fake, &dir("login-wrong"), cfg("falsch"), c.at(0));
    assert_eq!(core.state().error.as_deref(), Some(BoxError::Login.text().as_str()));
    assert_eq!(core.state().blocked, None, "nothing confirmed");
    assert!(fake.st.lock().unwrap().refused_logins >= 1);
    assert!(fake.calls().is_empty(), "no action ran without a login");
    let (core, _) = start(&fake, &dir("login-right"), cfg("geheim"), c.at(0));
    assert_eq!((core.state().error.as_deref(), core.state().blocked), (None, Some(false)));
    assert_eq!(
        core.state().tv.as_ref().map(|t| (t.name.as_str(), t.ip.as_deref(), t.online)),
        Some(("Fernseher", Some(TV_IP), true))
    );
}

/// The first contact pins the box's certificate (fritz.state keeps its hash, probe names it); a new certificate is
/// refused with the plain text and no change reaches the box; "Neu vertrauen" pins the new one.
#[test]
fn the_certificate_is_pinned_and_a_changed_one_refused_until_trust() {
    let fake = fake();
    let (a, b) = certs();
    let d = dir("pin");
    let c = Clock::new();
    let (mut core, _) = start(&fake, &d, cfg("geheim"), c.at(0));
    assert_eq!(file(&d).lines().next(), Some(format!("pin {}", hash(a)).as_str()));
    assert_eq!(core.probe().unwrap().3, hash(a));
    fake.set_cert(&b.cert, &b.key);
    core.tick(c.at(61));
    let changed = BoxError::CertChanged([0; 32]).text();
    assert_eq!(core.state().error.as_deref(), Some(changed.as_str()));
    assert_eq!(core.state().blocked, Some(false), "the last confirmed state stays beside the error");
    assert_eq!(core.block(c.at(62)), Err(changed.clone()));
    assert_eq!(fake.dev(TV).disallow, false);
    assert!(changes(&fake).is_empty(), "nothing went to a box with another certificate");
    assert!(file(&d).contains(&hash(a)), "the pin stays until Georg trusts anew");
    assert_eq!(core.trust(c.at(63)), Ok(hash(b)));
    assert!(file(&d).contains(&hash(b)));
    assert_eq!(core.state().error, None);
    core.block(c.at(64)).unwrap();
    assert!(fake.dev(TV).disallow);
}

/// Block and free reach the box and are read back; the state follows the read value. A box that takes the call
/// but keeps the old value is an error, and the bar keeps what the box says.
#[test]
fn block_and_free_are_read_back() {
    let fake = fake();
    let c = Clock::new();
    let (mut core, _) = start(&fake, &dir("readback"), cfg("geheim"), c.at(0));
    core.block(c.at(1)).unwrap();
    assert!(fake.dev(TV).disallow);
    assert_eq!(core.state().blocked, Some(true));
    let calls = fake.calls();
    let at = calls.iter().position(|l| l == &format!("DisallowWANAccessByIP {TV_IP} 1")).unwrap();
    assert_eq!(calls[at + 1], format!("GetWANAccessByIP {TV_IP}"), "the change is read back");
    core.free(None, c.at(2)).unwrap();
    assert!(!fake.dev(TV).disallow);
    assert_eq!((core.state().blocked, core.state().until), (Some(false), None));
    fake.st.lock().unwrap().ignore_changes = true;
    assert_eq!(core.block(c.at(3)), Err(BoxError::NotTaken.text()));
    assert_eq!(core.state().blocked, Some(false));
}

/// A change made in the box itself reaches the state at the next poll; a box that blocks while a free time runs
/// ends that free time.
#[test]
fn the_state_follows_the_box() {
    let fake = fake();
    let d = dir("follows");
    let c = Clock::new();
    let (mut core, _) = start(&fake, &d, cfg("geheim"), c.at(0));
    core.free(Some(T0 + 3600), c.at(1)).unwrap();
    fake.st.lock().unwrap().devs[0].disallow = true;
    core.tick(c.at(2));
    assert_eq!(core.state().blocked, Some(false), "not polled yet");
    core.tick(c.at(7));
    assert_eq!((core.state().blocked, core.state().until), (Some(true), None));
    assert!(!file(&d).contains("free"), "the box's block ended the grant");
}

/// While the bar's list is open (its `looking` every 5 s) the box is polled every 5 s, at once when the last read
/// is old; `looking` itself asks the box nothing, and once the bar stops sending it the poll is back to 60 s.
#[test]
fn the_open_list_polls_every_5_s_until_the_bar_stops_asking() {
    let fake = fake();
    let c = Clock::new();
    let (mut core, _) = start(&fake, &dir("looking"), cfg("geheim"), c.at(0));
    assert_eq!(core.wait(c.at(0)), POLL, "nobody looks: the slow poll");
    let calls = fake.calls().len();
    core.looking(c.at(30));
    assert_eq!(fake.calls().len(), calls, "looking itself asks the box nothing");
    assert_eq!(core.wait(c.at(30)), Duration::ZERO, "the last read is 30 s old: at once");
    fake.st.lock().unwrap().devs[0].disallow = true;
    core.tick(c.at(30));
    assert_eq!(core.state().blocked, Some(true), "the box's own change reached the state");
    assert_eq!(core.wait(c.at(30)), POLL_FAST);
    core.looking(c.at(33));
    assert_eq!(core.wait(c.at(33)), Duration::from_secs(2), "a fresh read is not asked again early");
    core.tick(c.at(35));
    assert_eq!(core.wait(c.at(35)), POLL_FAST, "still looking");
    core.tick(c.at(40));
    assert_eq!(core.wait(c.at(40)), POLL_FAST, "the reminder at 33 s holds until 43 s");
    core.tick(c.at(45));
    assert_eq!(core.wait(c.at(45)), POLL, "the bar stopped asking: back to the slow poll");
}

/// The box gone: the grey state with the reason, the last confirmed state kept; back: the error goes.
#[test]
fn the_box_gone_and_back() {
    let fake = fake();
    let c = Clock::new();
    let (mut core, _) = start(&fake, &dir("gone"), cfg("geheim"), c.at(0));
    fake.set_up(false);
    core.tick(c.at(60));
    let e = core.state().error.clone().unwrap();
    assert!(e.starts_with("Fritzbox nicht erreichbar"), "{e}");
    assert_eq!(core.state().blocked, Some(false));
    assert!(core.block(c.at(61)).unwrap_err().starts_with("Fritzbox nicht erreichbar"));
    fake.set_up(true);
    core.tick(c.at(120));
    assert_eq!((core.state().error.as_deref(), core.state().blocked), (None, Some(false)));
}

/// The TV is looked up by its MAC at every change: with a new address from the box's DHCP, the block goes to it.
/// A free that fails (the TV has no address) puts the old grant back, so fritz.state keeps no free time the box
/// never got.
#[test]
fn a_tv_with_a_new_address_is_found_by_its_mac() {
    let fake = fake();
    let c = Clock::new();
    let d = dir("newip");
    let (mut core, _) = start(&fake, &d, cfg("geheim"), c.at(0));
    fake.st.lock().unwrap().devs[0].ip = "192.168.100.40".into();
    core.block(c.at(1)).unwrap();
    assert_eq!(changes(&fake), ["DisallowWANAccessByIP 192.168.100.40 1"]);
    assert_eq!(core.state().tv.as_ref().and_then(|t| t.ip.as_deref()), Some("192.168.100.40"));
    fake.st.lock().unwrap().devs[0].ip = String::new();
    assert_eq!(core.free(None, c.at(2)), Err(BoxError::NoAddress.text()));
    assert!(!file(&d).contains("free"), "the failed free left no grant: {}", file(&d));
    assert_eq!(core.state().until, None);
}

/// A nonce the box has forgotten is answered with a new challenge, and fritzd answers that one at once: the change
/// goes through with exactly one refused try and no login error (a box keeps a nonce only for a while).
#[test]
fn an_expired_nonce_is_answered_anew() {
    let fake = fake();
    let c = Clock::new();
    let (mut core, _) = start(&fake, &dir("nonce"), cfg("geheim"), c.at(0));
    fake.expire_nonces();
    let refused = fake.st.lock().unwrap().refused_logins;
    core.block(c.at(1)).unwrap();
    assert!(fake.dev(TV).disallow);
    assert_eq!(fake.st.lock().unwrap().refused_logins, refused + 1);
    assert_eq!((core.state().error.as_deref(), core.state().blocked), (None, Some(true)));
}

/// A box back on another HTTPS port (it restarted) is found again: a call that cannot reach the box drops what the
/// description said, so the next poll asks the description and the security port anew.
#[test]
fn a_box_back_on_another_https_port_is_found_again() {
    let fake = fake();
    let c = Clock::new();
    let (mut core, _) = start(&fake, &dir("newport"), cfg("geheim"), c.at(0));
    fake.move_https();
    core.tick(c.at(60));
    let e = core.state().error.clone().unwrap();
    assert!(e.starts_with("Fritzbox nicht erreichbar"), "{e}");
    core.tick(c.at(120));
    assert_eq!((core.state().error.as_deref(), core.state().blocked), (None, Some(false)));
}

/// The settings page's device list and status line; a user without the right to change settings is named as such.
#[test]
fn devices_probe_and_a_user_without_rights() {
    let fake = fake();
    let c = Clock::new();
    let (mut core, _) = start(&fake, &dir("probe"), cfg("geheim"), c.at(0));
    let d = core.devices().unwrap();
    assert_eq!(
        d.iter().map(|h| (h.name.as_str(), h.mac.as_str(), h.online)).collect::<Vec<_>>(),
        [("Fernseher", TV, true), ("Laptop", OTHER, false)]
    );
    let (model, os, may, _) = core.probe().unwrap();
    assert_eq!((model.as_str(), os.as_str(), may), ("FRITZ!Box 7590", "154.08.20", true));
    fake.st.lock().unwrap().admin = false;
    assert!(!core.probe().unwrap().2);
    assert_eq!(core.block(c.at(1)), Err(BoxError::NotAllowed.text()));
}

/// R9: without a box user fritzd contacts nothing, not even the description; it answers that it is not set up.
#[test]
fn no_contact_before_the_box_user_is_set() {
    let fake = fake();
    let c = Clock::new();
    let (mut core, _) = start(&fake, &dir("r9"), Config { login: None, tv: Some(TV.into()), problem: None }, c.at(0));
    core.tick(c.at(600));
    assert!(core.block(c.at(601)).unwrap_err().contains("nicht eingerichtet"));
    assert!(core.devices().is_err());
    assert_eq!(fake.st.lock().unwrap().conns, 0);
    assert!(!core.state().set_up);
    core.set_config(cfg("geheim"), c.at(602));
    assert!(core.state().set_up && core.state().blocked == Some(false));
}
