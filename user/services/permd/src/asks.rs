//! The kernel's asks: a line each (crates/policy-mcp asks.rs `ask_line`), one question at a time to Georg, his
//! answer to the kernel. „immer“ and „nie“ are kept as settings first (`core::Permd::keep`), so a program that
//! tries again at once finds the rule and is not asked again.

use crate::programs::shown;
use bitsinstall::confirm::{Input, PermChoice};
use bitsinstall::decide::{Confirmer, Outcome};
use bitsinstall::log;
use std::time::{Duration, Instant};

/// One ask as the kernel sent it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ask {
    pub id: u64,
    pub program: u64,
    pub pid: u32,
    pub uid: u32,
    /// `policy::class_name`: path, net, device, signal, mcp_action, scheduling.
    pub class: String,
    pub timeout_ms: u64,
    /// The rule for exactly this access, without its decision (`policy::text::body`).
    pub rule: String,
    /// The access in German words.
    pub what: String,
}

pub fn parse(line: &str) -> Option<Ask> {
    let f: Vec<&str> = line.split('\t').collect();
    let [kind, id, program, pid, uid, class, timeout_ms, rule, what] = f[..] else { return None };
    if kind != "ask" {
        return None;
    }
    Some(Ask {
        id: id.parse().ok()?,
        program: program.parse().ok()?,
        pid: pid.parse().ok()?,
        uid: uid.parse().ok()?,
        class: class.to_string(),
        timeout_ms: timeout_ms.parse().ok()?,
        rule: rule.to_string(),
        what: what.to_string(),
    })
}

/// The question's title and text („BitsOS fragt“: what wants what, and what the answers do).
pub fn question(a: &Ask, program: &str) -> (String, String) {
    let who = shown(program);
    let mut w = a.rule.split(' ');
    let wants = match (w.next(), w.next()) {
        (Some("device"), Some(c)) => crate::keys::class(c).map(|x| x.wants),
        _ => None,
    };
    let title = match wants {
        Some(w) => format!("{who} möchte {w}"),
        None => format!("{who} möchte: {}", a.what),
    };
    let text = format!(
        "Programm: {who} ({program}, Prozess {})\nZugriff: {}\n\nEinmal: nur dieses Mal. Immer: merken und nicht mehr fragen. Nie: merken und immer verbieten.\nDie Regeln stehen unter den Einstellungen perm.{program}.* und lassen sich dort ändern und zurücknehmen.\nOhne Antwort in {} s gilt die Vorgabe.",
        a.pid,
        a.what,
        a.timeout_ms.div_ceil(1000)
    );
    (title, text)
}

/// What permd does with Georg's answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    /// Answer the kernel; `keep`: keep the answer as a rule first.
    Answer { allow: bool, keep: bool },
    /// Say nothing: the ask ends at its deadline with the class default.
    Leave,
}

/// The rule of PM-3 for an outcome: only real input decides; Esc and an injected answer refuse this time, no
/// answer leaves the deadline to decide.
pub fn act(o: Outcome) -> Act {
    match o {
        Outcome::Perm { choice, input: Input::Physical } => match choice {
            PermChoice::Once => Act::Answer { allow: true, keep: false },
            PermChoice::Always => Act::Answer { allow: true, keep: true },
            PermChoice::Never => Act::Answer { allow: false, keep: true },
        },
        // Not Georg's hand: refused this time, nothing kept.
        Outcome::Perm { .. } | Outcome::Answer { .. } | Outcome::Access { .. } => Act::Answer { allow: false, keep: false },
        Outcome::Timeout | Outcome::NoSession | Outcome::Ended => Act::Leave,
    }
}

/// Asks Georg about `a` (`program` its package) through `c` within the time the kernel gives it (counted from
/// `got`, when the line came).
pub fn ask_georg(c: &dyn Confirmer, a: &Ask, program: &str, got: Instant) -> Act {
    let left = Duration::from_millis(a.timeout_ms).saturating_sub(got.elapsed());
    if left.is_zero() {
        log::info(&format!("ask {}: its time ran out before it could be asked", a.id));
        return Act::Leave;
    }
    let (title, text) = question(a, program);
    let o = c.ask_perm(a.id, &title, &text, left);
    let act = act(o);
    let how = match o {
        Outcome::Perm { choice, input } => format!("{} ({})", choice.name(), input.name()),
        Outcome::Answer { input, .. } => format!("refused ({})", input.name()),
        other => format!("{other:?}"),
    };
    log::info(&format!("ask {}: {program} {}: {how}", a.id, a.rule));
    act
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: &str = "ask\t7\t142\t901\t1000\tdevice\t30000\tdevice microphone /dev/snd/pcmC0D0c\tGerät Microphone (/dev/snd/pcmC0D0c) öffnen";

    /// The kernel's ask line is read whole and becomes „<Programm> möchte auf das Mikrofon zugreifen“.
    #[test]
    fn the_kernels_line_and_the_question() {
        let a = parse(LINE).unwrap();
        assert_eq!((a.id, a.program, a.pid, a.uid, a.timeout_ms), (7, 142, 901, 1000, 30_000));
        assert_eq!((a.class.as_str(), a.rule.as_str()), ("device", "device microphone /dev/snd/pcmC0D0c"));
        let (title, text) = question(&a, "brave");
        assert_eq!(title, "Brave möchte auf das Mikrofon zugreifen");
        assert!(text.contains("Programm: Brave (brave, Prozess 901)") && text.contains("perm.brave.*") && text.contains("in 30 s"), "{text}");
        let mut p = a.clone();
        p.rule = String::from("path r /home/user/x");
        p.what = String::from("Datei /home/user/x lesen");
        assert_eq!(question(&p, "brave").0, "Brave möchte: Datei /home/user/x lesen");
        for bad in ["", "ask\t1", &LINE.replace("ask\t", "frob\t"), &LINE.replace("\t7\t", "\tx\t"), &format!("{LINE}\textra")] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
    }

    /// Only a choice from real input answers; injected input and Esc refuse this time, no answer leaves the deadline.
    #[test]
    fn only_real_input_decides_and_no_answer_leaves_the_deadline() {
        let p = Input::Physical;
        assert_eq!(act(Outcome::Perm { choice: PermChoice::Once, input: p }), Act::Answer { allow: true, keep: false });
        assert_eq!(act(Outcome::Perm { choice: PermChoice::Always, input: p }), Act::Answer { allow: true, keep: true });
        assert_eq!(act(Outcome::Perm { choice: PermChoice::Never, input: p }), Act::Answer { allow: false, keep: true });
        for i in [Input::Injected, Input::None] {
            assert_eq!(act(Outcome::Perm { choice: PermChoice::Always, input: i }), Act::Answer { allow: false, keep: false }, "{i:?}");
        }
        assert_eq!(act(Outcome::Answer { yes: false, input: p }), Act::Answer { allow: false, keep: false }, "Esc refuses this time");
        assert_eq!(act(Outcome::Answer { yes: true, input: p }), Act::Answer { allow: false, keep: false }, "a plain yes is no answer to it");
        for o in [Outcome::Timeout, Outcome::NoSession, Outcome::Ended] {
            assert_eq!(act(o), Act::Leave);
        }
    }
}
