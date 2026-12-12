// Absicht: the circle wipe (Wechsel.dc.html .wipe, design v2 of 28.10.): the old picture with a hole growing from
// 50 % / 56 % of the screen (the design's fixed centre) to 150 % of the diagonal over the square root of 2; the new
// scene shows through it. The workspace switch, and the boot's leave (the design-v2 start scene is the old picture;
// the boot is "still": nothing of it is drawn before its leave). u_p runs the "sweep" curve, cubic-bezier(.7, 0, .2, 1).
void main() {
  vec2 p = as_px();
  vec2 c = R * vec2(0.5, 0.56);
  float r = u_p * 1.5 * sqrt((R.x * R.x + R.y * R.y) * 0.5);
  float d = length(p - c);
  gl_FragColor = as_pick(u_old, as_uv(p, vec4(0.0, 0.0, R))) * clamp(d - r + 0.5, 0.0, 1.0);
}
