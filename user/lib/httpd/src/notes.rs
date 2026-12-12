//! What the server tells its caller's log: refusals and failures it goes on after. Each kind is said the first 8
//! times and then at every power of two (bitsmcp's rule), so a knocking host cannot fill the log; the count goes
//! with it.

use std::collections::BTreeMap;
use std::sync::Mutex;

/// `(name, text)`: a stable name such as `peer.refused`, and the words.
pub type Hook = Box<dyn Fn(&'static str, &str) + Send + Sync>;

pub(crate) struct Notes {
    hook: Hook,
    counts: Mutex<BTreeMap<&'static str, u64>>,
}

impl Notes {
    pub fn new(hook: Hook) -> Notes {
        Notes { hook, counts: Mutex::new(BTreeMap::new()) }
    }

    pub fn say(&self, name: &'static str, text: impl FnOnce() -> String) {
        let n = {
            // A thread that panicked while counting left whole numbers: the counts stay usable.
            let mut c = self.counts.lock().unwrap_or_else(|p| p.into_inner());
            let n = c.entry(name).or_insert(0);
            *n += 1;
            *n
        };
        if n <= 8 || n.is_power_of_two() {
            (self.hook)(name, &format!("{} ({n} so far)", text()));
        }
    }
}
