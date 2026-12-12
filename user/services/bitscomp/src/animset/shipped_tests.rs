//! The build check of every shipped set (AS-1 (4)): each folder under `animsets/` (what the image puts under
//! `animset::DIR`, user/packaging/manifest.txt) is read as the runner reads it (`load::read`: the schema, the files,
//! the assembled text), and every program's text is compiled and linked by the GLSL reference compiler as GLSL ES
//! 1.00, fragment stage, as Smithay gets it: `#version 100` first, once as is and once with `DEBUG_FLAGS` defined
//! (Smithay compiles both), linked with Smithay's own vertex stage; and no program reads `gl_FragCoord`. No
//! glslangValidator on the host is a red with its reason, never a skip.

use std::path::{Path, PathBuf};
use std::process::Command;

use super::load;

const GLSLANG: &str = "/usr/bin/glslangValidator";

/// Smithay 0.7.0's shaders/implicit/texture.vert, the vertex stage its pixel programs are linked with, word for word:
/// a set's file that declared one of its names again (`matrix`, `tex_matrix`) would not link on the GPU.
const VERTEX: &str = "#version 100

uniform mat3 matrix;
uniform mat3 tex_matrix;

attribute vec2 vert;
attribute vec4 vert_position;

varying vec2 v_coords;

mat2 scale(vec2 scale_vec){
    return mat2(
        scale_vec.x, 0.0,
        0.0, scale_vec.y
    );
}

void main() {
    vec2 vert_transform_translation = vert_position.xy;
    vec2 vert_transform_scale = vert_position.zw;
    vec3 position = vec3(vert * scale(vert_transform_scale) + vert_transform_translation, 1.0);
    v_coords = (tex_matrix * position).xy;
    gl_Position = vec4(matrix * position, 1.0);
}
";

/// A scratch folder of its own, gone when the test ends, also when it fails.
pub(super) struct Scratch(pub(super) PathBuf);

impl Scratch {
    pub(super) fn new(name: &str) -> Scratch {
        let d = std::env::temp_dir().join(format!("bitscomp-shipped-sets-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&d).expect("scratch folder");
        Scratch(d)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0) {
            eprintln!("scratch folder {} stays: {e}", self.0.display());
        }
    }
}

/// Compiles and links `frag` with the vertex stage, `flags` before the files; Ok: the compiler's output, Err: its
/// words.
fn link(dir: &Path, frag: &str, flags: &[&str]) -> Result<String, String> {
    let (v, f) = (dir.join("set.vert"), dir.join("set.frag"));
    std::fs::write(&v, VERTEX).map_err(|e| e.to_string())?;
    std::fs::write(&f, frag).map_err(|e| e.to_string())?;
    let out = Command::new(GLSLANG).args(flags).arg(&v).arg(&f).output().map_err(|e| format!("{GLSLANG}: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    if out.status.success() {
        return Ok(text);
    }
    Err(format!("{text}{}", String::from_utf8_lossy(&out.stderr)))
}

/// Compiles and links `frag` with the vertex stage; Err: the compiler's words.
fn validate(dir: &Path, frag: &str) -> Result<(), String> {
    link(dir, frag, &["-l"]).map(|_| ())
}

/// The uniforms the linked program really reads (the compiler's reflection; one declared but never used is not
/// among them), Smithay's vertex stage's own included.
pub(super) fn reflect(dir: &Path, frag: &str) -> Result<Vec<String>, String> {
    let out = link(dir, frag, &["-l", "-q"])?;
    let list = out.split("Uniform reflection:\n").nth(1).ok_or_else(|| format!("no uniform reflection in:\n{out}"))?;
    Ok(list.lines().take_while(|l| !l.trim().is_empty()).filter_map(|l| l.split(':').next()).map(String::from).collect())
}

/// AS-1/AS-2: red if a shipped set (the default too) would be refused on the desktop: a shader GLES 1.00 rejects.
#[test]
fn every_shipped_set_is_read_whole_and_its_shaders_compile_and_link_as_gles_100() {
    assert!(
        Path::new(GLSLANG).is_file(),
        "{GLSLANG} is not on this host: the shipped sets' shaders cannot be checked (CachyOS package glslang)"
    );
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("animsets");
    let folders = load::folders(&dir).expect("the shipped sets' folder");
    assert!(folders.iter().any(|f| f == "absicht"), "absicht ships: {folders:?}");
    // A-1: the default is a shipped set, or every start without a stored choice would move nothing.
    assert!(folders.iter().any(|f| f == super::DEFAULT), "the default set {} ships: {folders:?}", super::DEFAULT);
    let tmp = Scratch::new("all");
    let mut checked = 0;
    for (i, f) in folders.iter().enumerate() {
        let set = load::read(&dir, f, i as u64 + 1).unwrap_or_else(|e| panic!("the shipped set {f} is refused: {e}"));
        for p in &set.progs {
            assert!(
                !p.source.contains("gl_FragCoord"),
                "{f}/{} ({}): as_px(), never gl_FragCoord (a preview is a card, source.rs)",
                p.def.shader,
                p.name
            );
            for head in ["#version 100\n", "#version 100\n#define DEBUG_FLAGS\n"] {
                let text = format!("{head}{}", p.source);
                if let Err(e) = validate(&tmp.0, &text) {
                    panic!("{f}/{} ({}) does not compile or link:\n{e}", p.def.shader, p.name);
                }
                checked += 1;
            }
        }
    }
    assert!(checked >= 2 * 8, "absicht alone has 8 programs ({checked} texts checked)");
}

/// The shader check itself: red if it passes an undeclared name or a set that redeclares the prelude's names.
#[test]
fn the_check_finds_a_broken_shader() {
    assert!(Path::new(GLSLANG).is_file(), "{GLSLANG} is not on this host");
    let tmp = Scratch::new("broken");
    let text = |body: &str| format!("#version 100\n{}", super::source::assemble(super::Event::Ambient, body));
    let got = validate(&tmp.0, &text("void main() { gl_FragColor = vec4(undeclared); }"));
    assert!(got.is_err_and(|e| e.contains("undeclared")), "an undeclared name is found, at its own line");
    let got = validate(&tmp.0, &text("uniform vec2 R;\nvoid main() {}"));
    assert!(got.is_err(), "a set may not declare the prelude's names again");
    let got = validate(&tmp.0, &text("uniform float matrix;\nvoid main() { gl_FragColor = vec4(matrix); }"));
    assert!(got.is_err(), "nor a name of Smithay's vertex stage with another type: it does not link");
    assert_eq!(validate(&tmp.0, &text("void main() { gl_FragColor = vec4(u_p); }")), Ok(()), "a good one passes");
}
