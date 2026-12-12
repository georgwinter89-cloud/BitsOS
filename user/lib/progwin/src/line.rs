//! bitscomp's end of one program's line as rules: what may come in which order (a service's line asks and opens no
//! window), and the window's look that the messages build. Any message that breaks a rule ends the line with the
//! reason (no part of it is kept).

use crate::look::Look;
use crate::msg::{ToDesk, VERSION, decode};
use crate::svc::{Note, Pages, Pick};

/// What a message changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// The hello: the window the program asks for.
    Hello(String),
    /// A new look (the whole window).
    Look,
    /// One part, by its id.
    Patch(String),
    /// The service's first message: the window whose service it is (no window opens).
    Serve(String),
    /// A notification within its bounds.
    Notify(Note),
    /// A file request with a valid id (its other bounds are answered by that id).
    Pick(Pick),
    /// A page request with a valid id (likewise).
    Pages(Pages),
    /// A picture of question `id` (base64).
    Picture { id: u64, data: String },
    /// A question to the AI.
    Ask { id: u64, schema: serde_json::Value, text: String },
}

#[derive(Default)]
pub struct Line {
    hello: bool,
    /// The line is a service's: no window, so no look.
    serves: bool,
    look: Option<Look>,
}

impl Line {
    /// The look the messages so far built (None before the first).
    pub fn look(&self) -> Option<&Look> {
        self.look.as_ref()
    }

    fn greet(&mut self, version: u32) -> Result<(), String> {
        if version != VERSION {
            return Err(format!("the program speaks version {version}, bitscomp {VERSION}"));
        }
        self.hello = true;
        Ok(())
    }

    /// Takes one frame's body.
    pub fn take(&mut self, body: &[u8]) -> Result<Change, String> {
        let m: ToDesk = decode(body)?;
        match (self.hello, m) {
            (false, ToDesk::Hello { version, window }) => {
                self.greet(version)?;
                Ok(Change::Hello(window))
            }
            (false, ToDesk::Serve { version, window }) => {
                self.greet(version)?;
                self.serves = true;
                Ok(Change::Serve(window))
            }
            (false, _) => Err("the first message is no hello".into()),
            (true, ToDesk::Hello { .. } | ToDesk::Serve { .. }) => Err("a second hello".into()),
            (true, ToDesk::Look(_) | ToDesk::Patch(_)) if self.serves => Err("a service's line has no window to show a look in".into()),
            (true, ToDesk::Notify(n)) => {
                crate::svc::note(&n)?;
                Ok(Change::Notify(n))
            }
            (true, ToDesk::Pick(p)) => {
                crate::svc::request_id(&p.id)?;
                Ok(Change::Pick(p))
            }
            (true, ToDesk::Pages(p)) => {
                crate::svc::request_id(&p.id)?;
                Ok(Change::Pages(p))
            }
            (true, ToDesk::Picture { id, data }) => Ok(Change::Picture { id, data }),
            (true, ToDesk::Ask { id, schema, text }) => Ok(Change::Ask { id, schema, text }),
            (true, ToDesk::Look(l)) => {
                crate::check::check(&l)?;
                self.look = Some(l);
                Ok(Change::Look)
            }
            (true, ToDesk::Patch(part)) => {
                // Changed in place: a refused patch ends the line, so the look it leaves is never used.
                let now = self.look.as_mut().ok_or("a patch before the first look")?;
                let id = part.id().to_string();
                now.root.replace(part).map_err(|p| format!("a patch for part {}, which the look does not have", p.id()))?;
                crate::check::check(now)?;
                Ok(Change::Patch(id))
            }
        }
    }
}
