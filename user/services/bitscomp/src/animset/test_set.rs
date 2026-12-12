//! A made-up set with every event and a variant, for the runner's and the desktop glue's tests: no file, no
//! compiler, every program reading every picture.

use std::rc::Rc;

use super::curve::Curve;
use super::load::{Prog, Set};
use super::manifest::Def;
use super::runner::{Entry, State};
use super::{Event, Part, Shape};

/// `event`'s program, a one-shot `ms` long (a notice's way out half of it).
pub fn prog(event: Event, ms: u32) -> Prog {
    let (ms, ms_out) = match event.shape() {
        Shape::Continuous => (0, 0),
        _ if event == Event::Notice => (ms, ms / 2),
        _ => (ms, 0),
    };
    let parts = Part::ALL.into_iter().filter(|p| p.event() == Some(event)).collect();
    let shader = format!("{}.frag", event.name());
    let def = Def { shader, ms, ms_out, curve: Curve::Linear, reach: 0, still: false, parts };
    Prog { name: event.name().to_string(), event, variant: false, def, source: String::new(), samples: [true; 3] }
}

/// A set `id` with every event, one-shots of `len` ms, and the variant `glitch` (a switch of 800 ms).
pub fn set(id: &str, tag: u64, len: u32) -> Rc<Set> {
    let mut progs: Vec<Prog> = Event::ALL.iter().map(|e| prog(*e, len)).collect();
    let mut glitch = prog(Event::WorkspaceSwitch, 800);
    (glitch.name, glitch.variant) = ("glitch".into(), true);
    progs.push(glitch);
    Rc::new(Set { tag, id: id.into(), name_de: id.into(), name_en: id.into(), progs })
}

/// Its entry, compiled (`ready`) or only read.
pub fn entry(s: &Rc<Set>, ready: bool) -> Entry {
    let state = if ready { State::Ready(s.clone()) } else { State::Read(s.clone()) };
    Entry { id: s.id.clone(), name_de: s.name_de.clone(), name_en: s.name_en.clone(), state }
}
