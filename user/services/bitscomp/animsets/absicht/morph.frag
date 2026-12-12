// Absicht, variant morph (as a window closing; WerkbankTeile's .blk layout morph): the window's last picture flies
// from its place to its chip (u_to; a closed window's is its middle) on the entry curve, its corners rounding to the
// cards' radius, and fades in the second half. u_p is linear here.
void main() {
  vec2 p = as_px();
  float e = as_rise(u_p);
  vec4 at = mix(u_rect, u_to, e);
  float fade = clamp((u_p - 0.5) / 0.5, 0.0, 1.0);
  float radius = min(mix(0.0, u_radius.y, e), 0.5 * min(at.z, at.w));
  float inside = clamp(0.5 - as_rbox(p, at.xy + at.zw * 0.5, at.zw * 0.5, radius), 0.0, 1.0);
  gl_FragColor = as_pick(u_win, as_uv(p, at)) * inside * (1.0 - fade);
}
