//! One set element's data, as `fx::Kind::Set` carries it to the renderer: which compiled program, its uniforms
//! (`source::UNIFORMS`), and where each of its pictures comes from. Equal data, equal picture: the element gets a new
//! commit (its area is drawn again) only when any of it changes. A set element is never part of a blur under glass
//! or of another element's picture (`fx::seal`, `fx_gl::prepare`): as the beam before it, each of its steps would be
//! a new blur.

use smithay::backend::renderer::gles::UniformValue;

/// Where a sampler's picture comes from; the renderer makes it before the frame (`fx_gl::sets::prepare`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Tex {
    /// None: a transparent pixel.
    #[default]
    None,
    /// The window's own elements, held out of the frame and drawn into a picture of this rect (output px) each frame:
    /// an opening window (`render::Hidden`).
    Hidden([i32; 4]),
    /// The last frame on the screen, this rect of it (output px), taken once per `serial`: a switch's old picture,
    /// a closed window's last one.
    Cut { serial: u64, rect: [i32; 4] },
    /// What lies under the element in this frame, over the element's area: a switch's new picture.
    Live,
}

/// The uniforms of `source::UNIFORMS` but the samplers.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Uniforms {
    pub r: [f32; 2],
    pub t: f32,
    pub a: [f32; 3],
    pub dark: f32,
    pub scale: f32,
    pub glow: f32,
    pub bg: [f32; 4],
    pub radius: [f32; 2],
    pub origin: [f32; 2],
    pub area: [f32; 4],
    pub rect: [f32; 4],
    pub to: [f32; 4],
    pub from: [f32; 2],
    pub prev: [f32; 4],
    pub prev_p: f32,
    pub look: [f32; 4],
    pub color: [f32; 4],
    pub p: f32,
    pub ut: f32,
    pub state: f32,
    pub level: f32,
    pub progress: f32,
    pub part: f32,
}

impl Uniforms {
    /// The values in `source::UNIFORMS`' order (its samplers follow them): the renderer names them from that table.
    pub fn values(&self) -> [UniformValue; 23] {
        let f = UniformValue::_1f;
        let v2 = |v: [f32; 2]| UniformValue::_2f(v[0], v[1]);
        let v3 = |v: [f32; 3]| UniformValue::_3f(v[0], v[1], v[2]);
        let v4 = |v: [f32; 4]| UniformValue::_4f(v[0], v[1], v[2], v[3]);
        [
            v2(self.r),
            f(self.t),
            v3(self.a),
            f(self.dark),
            f(self.scale),
            f(self.glow),
            v4(self.bg),
            v2(self.radius),
            v2(self.origin),
            v4(self.area),
            v4(self.rect),
            v4(self.to),
            v2(self.from),
            v4(self.prev),
            f(self.prev_p),
            v4(self.look),
            v4(self.color),
            f(self.p),
            f(self.ut),
            f(self.state),
            f(self.level),
            f(self.progress),
            f(self.part),
        ]
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SetDraw {
    /// The set's `load::Set::tag`: its compiled programs.
    pub tag: u64,
    /// The program's index in the set.
    pub prog: usize,
    pub u: Uniforms,
    /// u_win, u_old, u_new (`source::SAMPLERS`).
    pub tex: [Tex; 3],
}
