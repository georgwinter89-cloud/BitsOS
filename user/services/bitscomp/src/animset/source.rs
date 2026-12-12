//! The text a set's shader is compiled as: the prelude below, then the set's file. One function makes it, for the
//! renderer (`fx_gl::sets`, through Smithay's custom pixel shaders, which put `#version 100` before it) and for the
//! build check of the shipped sets (`shipped_tests`), so what is checked is what runs.
//!
//! A set's file declares none of the prelude's names (no `precision`, no `uniform`), writes `gl_FragColor`
//! premultiplied, and paints over the real scene: what it leaves transparent shows the desktop as it is. Coordinates
//! are output pixels, origin top left (`as_px()`), never `gl_FragCoord`: a frame goes into a scanout window, and a
//! preview into a card on the settings page, whose own output is `R` with its corner at `u_origin`.

use std::sync::LazyLock;

use smithay::backend::renderer::gles::UniformType;

use super::{Event, Part, state};

/// Every uniform the runner sets, for every event (the ones an event does not have stay 0); the samplers are ints
/// naming their texture unit (`SAMPLERS`).
pub const UNIFORMS: &[(&str, UniformType)] = &[
    ("R", UniformType::_2f),
    ("T", UniformType::_1f),
    ("A", UniformType::_3f),
    ("u_dark", UniformType::_1f),
    ("u_scale", UniformType::_1f),
    ("u_glow", UniformType::_1f),
    ("u_bg", UniformType::_4f),
    ("u_radius", UniformType::_2f),
    ("u_origin", UniformType::_2f),
    ("u_area", UniformType::_4f),
    ("u_rect", UniformType::_4f),
    ("u_to", UniformType::_4f),
    ("u_from", UniformType::_2f),
    ("u_prev", UniformType::_4f),
    ("u_prev_p", UniformType::_1f),
    ("u_look", UniformType::_4f),
    ("u_color", UniformType::_4f),
    ("u_p", UniformType::_1f),
    ("u_t", UniformType::_1f),
    ("u_state", UniformType::_1f),
    ("u_level", UniformType::_1f),
    ("u_progress", UniformType::_1f),
    ("u_part", UniformType::_1f),
    ("u_win", UniformType::_1i),
    ("u_old", UniformType::_1i),
    ("u_new", UniformType::_1i),
];

/// The samplers and their texture units: unit 0 is Smithay's own, so the set's pictures start at 1.
pub const SAMPLERS: [(&str, u32); 3] = [("u_win", 1), ("u_old", 2), ("u_new", 3)];

/// Before the uniforms: the precision and what Smithay's pixel programs declare themselves.
const HEAD: &str = r#"#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif
uniform float alpha;
uniform vec2 size;
varying vec2 v_coords;
#if defined(DEBUG_FLAGS)
uniform float tint;
#endif
"#;

/// The helpers after the uniforms and defines (spec §7.3).
const HELPERS: &str = r#"vec2 as_px() {
  return u_area.xy - u_origin + v_coords * u_area.zw;
}
vec2 as_uv(vec2 p, vec4 r) {
  return (p - r.xy) / max(r.zw, vec2(1.0));
}
float as_inside(vec2 uv) {
  return step(0.0, uv.x) * step(uv.x, 1.0) * step(0.0, uv.y) * step(uv.y, 1.0);
}
vec4 as_pick(sampler2D s, vec2 uv) {
  return texture2D(s, clamp(uv, 0.0, 1.0)) * as_inside(uv);
}
float as_rbox(vec2 p, vec2 c, vec2 half_, float r) {
  vec2 q = abs(p - c) - half_ + vec2(r);
  return length(max(q, vec2(0.0))) + min(max(q.x, q.y), 0.0) - r;
}
float as_bz(float a, float b, float s) {
  float r = 1.0 - s;
  return 3.0 * r * r * s * a + 3.0 * r * s * s * b + s * s * s;
}
float as_bezier(float x1, float y1, float x2, float y2, float x) {
  x = clamp(x, 0.0, 1.0);
  float s = x;
  for (int i = 0; i < 8; i++) {
    float r = 1.0 - s;
    float d = 3.0 * r * r * x1 + 6.0 * r * s * (x2 - x1) + 3.0 * s * s * (1.0 - x2);
    if (abs(d) < 1e-4) {
      break;
    }
    s = clamp(s - (as_bz(x1, x2, s) - x) / d, 0.0, 1.0);
  }
  return as_bz(y1, y2, s);
}
float as_rise(float x) {
  return as_bezier(0.2, 0.8, 0.2, 1.0, x);
}
float as_there_and_back(float t, float period, float a, float b) {
  float p = fract(t / period) * 2.0;
  float k = p <= 1.0 ? as_bezier(0.42, 0.0, 0.58, 1.0, p) : as_bezier(0.42, 0.0, 0.58, 1.0, 2.0 - p);
  return a + (b - a) * k;
}
vec4 as_tap(sampler2D s, vec2 uv, float cut) {
  return texture2D(s, clamp(uv, 0.0, 1.0)) * mix(1.0, as_inside(uv), cut);
}
vec4 as_blur13(sampler2D s, vec2 uv, vec2 b, float cut) {
  vec4 c = as_tap(s, uv, cut) * 4.0;
  c += (as_tap(s, uv + vec2(b.x, 0.0), cut) + as_tap(s, uv - vec2(b.x, 0.0), cut) +
        as_tap(s, uv + vec2(0.0, b.y), cut) + as_tap(s, uv - vec2(0.0, b.y), cut)) * 2.0;
  c += (as_tap(s, uv + b, cut) + as_tap(s, uv - b, cut) +
        as_tap(s, uv + vec2(b.x, -b.y), cut) + as_tap(s, uv + vec2(-b.x, b.y), cut)) * 1.5;
  c += as_tap(s, uv + vec2(2.0 * b.x, 0.0), cut) + as_tap(s, uv - vec2(2.0 * b.x, 0.0), cut) +
       as_tap(s, uv + vec2(0.0, 2.0 * b.y), cut) + as_tap(s, uv - vec2(0.0, 2.0 * b.y), cut);
  return c / 22.0;
}
"#;

/// The GLSL name of a `#define` from a Rust name (`ring-top` → `RING_TOP`).
pub(crate) fn define_name(s: &str) -> String {
    s.replace('-', "_").to_ascii_uppercase()
}

/// The prelude, made once from the tables it shows: `UNIFORMS` (the samplers' `_1i` is a sampler2D), `Part` and the
/// ring states (`animset::state`), so a name the runner sets is the name the shader reads.
static PRELUDE: LazyLock<String> = LazyLock::new(|| {
    let mut s = String::from(HEAD);
    for (name, t) in UNIFORMS {
        let ty = match t {
            UniformType::_1f => "float",
            UniformType::_2f => "vec2",
            UniformType::_3f => "vec3",
            UniformType::_4f => "vec4",
            UniformType::_1i => "sampler2D",
            other => unreachable!("no set uniform is a {other:?}"),
        };
        s.push_str(&format!("uniform {ty} {name};\n"));
    }
    for p in Part::ALL {
        s.push_str(&format!("#define PART_{} {}.0\n", define_name(p.name()), p as u8));
    }
    for r in crate::desk::Ring::ALL {
        let (v, name) = state(r);
        s.push_str(&format!("#define STATE_{name} {v:.1}\n"));
    }
    s.push_str(HELPERS);
    s
});

/// The prelude, the event's `#define` and the set's file `body`, as the renderer compiles it.
pub fn assemble(event: Event, body: &str) -> String {
    format!("#define {}\n{}#line 1\n{body}\n", event.define(), *PRELUDE)
}
