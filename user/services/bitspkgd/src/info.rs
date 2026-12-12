//! The socket's `info` (CR-PK-7a-5): an installed program as bitspkg::about tells it, and the package the
//! loaded sources describe under that name.
//!
//! `installed`: `current`, `previous`, `versions`, `desc_de`, `desc_en`, `program`, `with` (the Zusätze),
//! `origin {repo, name, version, packager, key, signer}`, `permissions` (German lines), `dates {version: Unix
//! seconds}`, `size {package, own, shared, data, cache}`, `needed_by` (always empty: D8), `notes` (what could not
//! be told, and why) and `lines` (all of it in German, one fact per line). Beside it `notes` (sources not loaded)
//! and `repo_error {kind, message}` when the sources' configuration cannot be read.

use crate::Ctx;
use crate::ops::refused;
use bitspkg::about::{self, About};
use bitspkg::kind::{Kind, Refusal};
use bitspkg::repo::search;
use settingsd::json::Json;

fn strs(v: &[String]) -> Json {
    Json::Arr(v.iter().map(|x| Json::Str(x.clone())).collect())
}

fn installed(a: &About) -> Json {
    let mut j = Json::obj().with("current", a.current.clone()).with("previous", a.previous.clone()).with("versions", strs(&a.versions));
    if let Some(m) = &a.manifest {
        j = j.with("desc_de", m.de.as_str()).with("desc_en", m.en.as_str()).with("program", m.program.clone()).with("with", strs(&m.with));
    }
    if let Some(o) = &a.origin {
        let g = Json::obj().with("repo", o.repo.as_str()).with("name", o.name.as_str()).with("version", o.version.as_str()).with("packager", o.packager.as_str()).with("key", o.key.as_str());
        j = j.with("origin", g.with("signer", a.signer.clone()));
    }
    let dates = Json::Obj(a.dates.iter().map(|(v, t)| (v.clone(), Json::from(*t))).collect());
    j = j.with("permissions", strs(&a.permissions)).with("dates", dates);
    if let Some(s) = &a.space {
        let data = s.data.as_ref();
        j = j.with(
            "size",
            Json::obj().with("package", s.package.bytes).with("own", s.own.bytes).with("shared", s.shared.bytes).with("data", data.map(|d| d.size.bytes)).with("cache", data.map(|d| d.cache.bytes)),
        );
    }
    j.with("needed_by", Json::Arr(Vec::new())).with("notes", strs(&a.notes)).with("lines", strs(&a.lines()))
}

pub fn info_op(cx: &Ctx, name: &str) -> Json {
    let st = cx.store();
    let mut r = Json::obj().with("ok", true).with("name", name);
    let prog = name.rsplit('/').next().unwrap_or(name);
    // Not installed is no error here (the sources may know the name); what cannot be read is said.
    let mut not_read = None;
    match about::about(&st, prog) {
        Ok(a) => r = r.with("installed", installed(&a)),
        Err(e) if e.kind == Kind::NotFound => {}
        Err(e) => {
            crate::event("pkg.op.info_unreadable", &[("program", prog), ("kind", e.kind.word()), ("reason", &e.text)]);
            not_read = Some(e);
        }
    }
    // The sources the same way (wave 51): a configuration that cannot be read, or a source not loaded, is said
    // in the answer, and with nothing found it is the refusal instead of "in no source".
    let mut no_repo = None;
    match cx.config(&st) {
        Ok(cfg) => {
            let (idx, missing) = search::indexes(&st.root, &cfg);
            if let Some((repo, p)) = search::find(&idx, name) {
                r = r.with("repo", Json::obj().with("repo", repo).with("name", p.name.as_str()).with("version", p.version.as_str()).with("desc", p.desc.as_str()).with("lines", strs(&search::info_lines(repo, p))));
            }
            if idx.is_empty() {
                no_repo = Some(Refusal::new(Kind::NotLoaded, format!("{name}: nicht installiert, und keine Quelle geladen: zuerst Aktualisieren (refresh)")));
            }
            r = r.with("notes", strs(&missing));
        }
        Err(e) => {
            let e = Refusal::new(Kind::Unreadable, format!("die Paketquellen sind nicht lesbar ({e})"));
            r = r.with("repo_error", Json::obj().with("kind", e.kind.word()).with("message", e.text.as_str()));
            no_repo = Some(e);
        }
    }
    if let Some(e) = not_read {
        // The installed program could not be read: with the sources' entry that is said beside it.
        return if r.get("repo").is_some() { r.with("installed_error", Json::obj().with("kind", e.kind.word()).with("message", e.text)) } else { refused(e) };
    }
    if r.get("installed").is_none() && r.get("repo").is_none() {
        return refused(no_repo.unwrap_or_else(|| Refusal::new(Kind::NotFound, format!("{name}: weder installiert noch in einer geladenen Quelle"))));
    }
    r
}
