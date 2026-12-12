// Absicht: the design's ambient motion (Main.dc.html), at the parts the still look leaves for it:
//   ground    .beam: a 140 px band crossing the screen in 9 s, its gradient to the accent at its lower edge
//   map       .radar: the conic sweep turning once in 6 s over the map's still disc
//   mark      .breathe: the mark's core, scale 1 to 1.12 and opacity .95 to .55 in 3.4 s
//   headline  .pulse: the dot before the headline, opacity 1 to .3 in 2.4 s
// u_t is 0 at Bewegung aus: no beam (it waits above the screen), the sweep at its start, the dots at rest.
vec4 dot_at(vec2 p, float s, float a) {
  vec2 c = u_rect.xy + u_rect.zw * 0.5;
  float sd = length(p - c) - u_rect.z * 0.5 * s;
  return vec4(A * a, a) * clamp(0.5 - sd, 0.0, 1.0);
}

void main() {
  vec2 p = as_px();
  float k = u_scale;
  if (u_part == PART_GROUND) {
    float from = -160.0 * k;
    float to = R.y + 40.0 * k;
    float top = floor(from + (to - from) * fract(u_t / 9.0) + 0.5);
    float band = floor(140.0 * k + 0.5);
    float y = (p.y - top) / band;
    float mid = u_dark > 0.5 ? 0.045 : 0.035;
    float peak = u_dark > 0.5 ? 0.12 : 0.08;
    float a = y < 0.7 ? mix(0.0, mid, y / 0.7) : mix(mid, peak, (y - 0.7) / 0.3);
    a *= step(0.0, y) * step(y, 1.0);
    gl_FragColor = vec4(A * a, a);
  } else if (u_part == PART_MAP) {
    vec2 q = p - (u_rect.xy + u_rect.zw * 0.5);
    float rr = u_rect.z * 0.5;
    float angle = fract(u_t / 6.0) * 6.2831853;
    float deg = mod(atan(q.x, -q.y) - angle, 6.2831853) / 6.2831853 * 360.0;
    float a = deg < 280.0 ? 0.0 : (deg - 280.0) / 80.0 * 0.38;
    gl_FragColor = vec4(A * a, a) * clamp(rr - length(q) + 0.5, 0.0, 1.0);
  } else if (u_part == PART_MARK) {
    gl_FragColor = dot_at(p, as_there_and_back(u_t, 3.4, 1.0, 1.12), as_there_and_back(u_t, 3.4, 0.95, 0.55));
  } else if (u_part == PART_HEADLINE) {
    gl_FragColor = dot_at(p, 1.0, as_there_and_back(u_t, 2.4, 1.0, 0.3));
  } else {
    gl_FragColor = vec4(0.0);
  }
}
