// Absicht, variant carousel (as a workspace switch; Wechsel.dc.html's turned cards): both pictures as cards on the
// ground, the old one leaving as the new one arrives: translateX(-off * 30px) rotateY(-off * 18deg) scale(.88),
// spread so one card leaves as the next comes, in perspective 1600 px. u_p runs the entry curve.
vec4 card(sampler2D s, float off) {
  vec2 p = as_px();
  float a = min(abs(off), 1.0);
  float shift = off * 0.94 * R.x;
  float scale = mix(1.0, 0.88, a);
  float turn = radians(-off * 18.0);
  float persp = 1600.0 * u_scale;
  vec2 c = R * 0.5;
  vec2 q = (p - c - vec2(shift, 0.0)) / scale;
  float co = cos(turn);
  float si = sin(turn);
  float x = q.x * persp / (persp * co - q.x * si);
  float f = persp / (persp + x * si);
  vec2 at = vec2(x, q.y / f) + c;
  float inside = clamp(0.5 - as_rbox(at, c, c, u_radius.y), 0.0, 1.0);
  return as_pick(s, at / R) * inside;
}

void main() {
  vec4 o = card(u_old, -u_p);
  vec4 n = card(u_new, 1.0 - u_p);
  vec4 c = o + u_bg * (1.0 - o.a);
  gl_FragColor = n + c * (1.0 - n.a);
}
