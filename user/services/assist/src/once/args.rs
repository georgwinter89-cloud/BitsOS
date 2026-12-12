//! The words after `assist --once`: `--json-schema FILE`, `--image FILE` (up to [`PICTURES_MAX`]), `--role ROLE`
//! and the question, and the files they name read. Every refusal is one German sentence; the caller ends with
//! code 2, as for any other wrong call. A program's question over its window's line (`serve::program`) is held to
//! the same bounds by the same checks: [`question`], [`form_of`], [`picture`], [`too_many`].

use crate::conv::Image;
use crate::form::Form;
use crate::provider::program::PICTURES_MAX;
use crate::provider::program::pictures::PICTURE_MAX;
use std::io::Read;

/// The biggest picture file: the line's bound for a program's question (progwin's `ASK_PICTURE_MAX`, 7.5 MB, which
/// says why), so both ways take the same pictures.
pub const FILE_MAX: usize = progwin::msg::ASK_PICTURE_MAX;
/// The most base64 of one picture: 10 MB, what the providers take. HELPER.md's [`PICTURE_MAX`] (12 MiB) is the
/// helper protocol's own bound, above this one.
const BASE64_MAX: usize = FILE_MAX.div_ceil(3) * 4;
const _: () = assert!(BASE64_MAX <= PICTURE_MAX);
/// The biggest schema file: a form, not a document.
const SCHEMA_MAX: usize = 64 << 10;
/// The longest question in bytes: the line's bound (progwin's `ASK_TEXT_MAX`, an argument's longest, which says
/// why), so `assist --once` and a program's question take the same questions.
pub const TEXT_MAX: usize = progwin::msg::ASK_TEXT_MAX;

#[derive(Debug, Default, PartialEq)]
pub struct Args<'a> {
    pub schema: Option<&'a str>,
    pub images: Vec<&'a str>,
    pub role: Option<&'a str>,
    pub text: &'a str,
}

impl Args<'_> {
    /// A program's call: one of the three flags is there. It gets no tools, and the helper keeps nothing of it.
    pub fn program(&self) -> bool {
        self.schema.is_some() || !self.images.is_empty() || self.role.is_some()
    }
}

/// A role is one segment of a settings key, as settingsd names it.
fn role_word(r: &str) -> bool {
    !r.is_empty() && r.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

pub fn parse<'a>(words: &[&'a str]) -> Result<Args<'a>, String> {
    let mut a = Args::default();
    let mut text = None;
    let mut it = words.iter().copied();
    while let Some(w) = it.next() {
        let mut value = || it.next().ok_or(format!("Nach {w} fehlt der Wert."));
        match w {
            "--json-schema" if a.schema.is_some() => return Err("--json-schema steht nur einmal da.".into()),
            "--json-schema" => a.schema = Some(value()?),
            "--image" => {
                let f = value()?;
                if a.images.len() == PICTURES_MAX {
                    return Err(too_many(&format!("„{f}“")));
                }
                a.images.push(f);
            }
            "--role" if a.role.is_some() => return Err("--role steht nur einmal da.".into()),
            "--role" => {
                let r = value()?;
                if !role_word(r) {
                    return Err(format!("„{r}“ ist kein Name einer Rolle (nur Kleinbuchstaben, Ziffern, - und _)."));
                }
                a.role = Some(r);
            }
            t if text.is_none() => text = Some(t),
            t => return Err(format!("Nach der Frage steht noch „{t}“; die Frage gehört in ein einziges Wort (in Anführungszeichen).")),
        }
    }
    a.text = question(text.ok_or("Die Frage fehlt.")?)?;
    Ok(a)
}

/// The refusal of a picture past [`PICTURES_MAX`]; `which` names it.
pub fn too_many(which: &str) -> String {
    format!("Höchstens {PICTURES_MAX} Bilder je Frage; {which} wäre das {}.", PICTURES_MAX + 1)
}

/// The question's words, when they are there and within [`TEXT_MAX`].
pub fn question(text: &str) -> Result<&str, String> {
    if text.trim().is_empty() {
        return Err("Die Frage fehlt.".into());
    }
    if text.len() > TEXT_MAX {
        return Err(format!("Die Frage ist mit {} Bytes zu lang: höchstens {TEXT_MAX} Bytes je Frage.", text.len()));
    }
    Ok(text)
}

/// At most `max` bytes of `path`. Err: the German sentence (not there, not readable, too big).
fn read_at_most(path: &str, max: usize, too_big: impl Fn(u64) -> String) -> Result<Vec<u8>, String> {
    let f = std::fs::File::open(path).map_err(|e| format!("„{path}“ lässt sich nicht lesen ({e})."))?;
    let mut data = Vec::new();
    f.take(max as u64 + 1).read_to_end(&mut data).map_err(|e| format!("„{path}“ lässt sich nicht lesen ({e})."))?;
    if data.len() > max {
        let size = std::fs::metadata(path).map_or(data.len() as u64, |m| m.len());
        return Err(too_big(size));
    }
    Ok(data)
}

fn schema_too_big(which: &str) -> String {
    format!("{which} ist für ein Schema zu groß (höchstens {} KiB).", SCHEMA_MAX >> 10)
}

pub fn read_form(path: &str) -> Result<Form, String> {
    let data = read_at_most(path, SCHEMA_MAX, |_| schema_too_big(&format!("„{path}“")))?;
    let text = String::from_utf8(data).map_err(|_| format!("„{path}“ ist kein Text."))?;
    form_of(&text).map_err(|e| format!("{path}: {e}"))
}

/// A schema's text as the form an answer must fit, within [`SCHEMA_MAX`].
pub fn form_of(text: &str) -> Result<Form, String> {
    if text.len() > SCHEMA_MAX {
        return Err(schema_too_big("Das Schema"));
    }
    Form::parse(text)
}

/// "7,5": `n` bytes in MB as Georg reads a size.
fn mb(n: u64) -> String {
    format!("{:.1}", n as f64 / 1e6).replace('.', ",")
}

fn too_big(which: &str, n: u64) -> String {
    format!("{which} ist mit {} MB zu groß: ein Bild darf höchstens {} MB haben ({} MB in Base64, mehr nimmt die Claude-API nicht).", mb(n), mb(FILE_MAX as u64), BASE64_MAX / 1_000_000)
}

/// A picture file as it goes to the provider: PNG or JPEG by its first bytes, whatever its name says.
pub fn read_image(path: &str) -> Result<Image, String> {
    let which = format!("„{path}“");
    let data = read_at_most(path, FILE_MAX, |n| too_big(&which, n))?;
    picture(&which, &data)
}

/// The bytes of a picture as they go to the provider, when they are a PNG or JPEG of at most [`FILE_MAX`]; `which`
/// names it in the refusal.
pub fn picture(which: &str, data: &[u8]) -> Result<Image, String> {
    if data.len() > FILE_MAX {
        return Err(too_big(which, data.len() as u64));
    }
    let media_type = match progwin::Kind::of(data) {
        Some(progwin::Kind::Png) => "image/png",
        Some(progwin::Kind::Jpeg) => "image/jpeg",
        _ => return Err(format!("{which} ist kein PNG- oder JPEG-Bild.")),
    };
    let mut base64 = String::with_capacity(data.len().div_ceil(3) * 4);
    mcpreg::base64_into(data, &mut base64);
    Ok(Image { media_type: media_type.into(), base64 })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The flags in any order before or after the question, each picture once; without the parse a ninth picture, a
    /// second question or a role that is no key segment would reach the provider or the settings.
    #[test]
    fn the_words_after_once_are_read_or_refused_in_german() {
        let a = parse(&["--image", "a.png", "--json-schema", "f.json", "Was steht da?", "--image", "b.jpg", "--role", "chat"]).unwrap();
        assert_eq!(a, Args { schema: Some("f.json"), images: vec!["a.png", "b.jpg"], role: Some("chat"), text: "Was steht da?" });
        assert!(a.program());
        assert!(!parse(&["Hallo"]).unwrap().program(), "a plain question stays the console's");
        let nine: Vec<&str> = (0..=PICTURES_MAX).flat_map(|_| ["--image", "x.png"]).chain(["?"]).collect();
        assert!(parse(&nine).unwrap_err().contains("Höchstens 8 Bilder"));
        assert!(parse(&["--role", "Chat", "?"]).unwrap_err().contains("„Chat“"));
        assert!(parse(&["eins", "zwei"]).unwrap_err().contains("„zwei“"));
        assert!(parse(&["--image"]).unwrap_err().contains("--image"));
        assert_eq!(parse(&["--json-schema", "f"]).unwrap_err(), "Die Frage fehlt.");
        assert!(parse(&["--json-schema", "a", "--json-schema", "b", "?"]).is_err());
    }

    /// A picture is told by its first bytes and its size; without the check a text file, or a picture bigger than the
    /// Claude API's 10 MB of base64 (which it answers with 400), would go out.
    #[test]
    fn a_picture_is_png_or_jpeg_and_fits_the_smallest_provider_limit() {
        let dir = std::env::temp_dir().join(format!("assist-once-args-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = |name: &str, data: &[u8]| {
            let p = dir.join(name);
            std::fs::write(&p, data).unwrap();
            p.to_str().unwrap().to_string()
        };
        let png = read_image(&file("a.bild", b"\x89PNG\r\n\x1a\nrest")).unwrap();
        assert_eq!((png.media_type.as_str(), png.base64.as_str()), ("image/png", "iVBORw0KGgpyZXN0"));
        assert_eq!(read_image(&file("b.png", b"\xff\xd8\xff\xe0")).unwrap().media_type, "image/jpeg");
        assert!(read_image(&file("c.png", b"GIF89a")).unwrap_err().contains("kein PNG- oder JPEG-Bild"));
        let mut big = b"\x89PNG\r\n\x1a\n".to_vec();
        big.resize(FILE_MAX, 0);
        let fits = read_image(&file("d.png", &big)).unwrap();
        assert_eq!(fits.base64.len(), BASE64_MAX);
        big.push(0);
        let e = read_image(&file("e.png", &big)).unwrap_err();
        assert!(e.contains("zu groß") && e.contains("höchstens 7,5 MB") && e.contains("10 MB in Base64"), "{e}");
        assert!(read_image(&dir.join("fehlt.png").to_string_lossy()).unwrap_err().contains("lässt sich nicht lesen"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
