// Absicht, variant glitch (as a workspace switch; Verlauf.dc.html's sA between snapshots): over the old picture the
// new one comes in blurred, shifted, skewed and hue-turned. Keyframes 0 % (opacity 0, blur 10, translateX -40,
// skewX 6 deg), 30 % (opacity .6, blur 4, hue 40 deg), 100 % (none), each interval on the entry curve; the transform
// has no 30 % keyframe. u_p is linear here: the curves are the keyframes'.
void main() {
  vec2 p = as_px();
  float k = u_p;
  float first = k < 0.3 ? as_rise(k / 0.3) : 1.0;
  float second = k < 0.3 ? 0.0 : as_rise((k - 0.3) / 0.7);
  float whole = as_rise(k);
  float a = k < 0.3 ? mix(0.0, 0.6, first) : mix(0.6, 1.0, second);
  float blur = (k < 0.3 ? mix(10.0, 4.0, first) : mix(4.0, 0.0, second)) * u_scale;
  float dx = mix(-40.0, 0.0, whole) * u_scale;
  float skew = tan(radians(mix(6.0, 0.0, whole)));
  float hue = radians(k < 0.3 ? mix(0.0, 40.0, first) : mix(40.0, 0.0, second));
  vec4 old = as_pick(u_old, as_uv(p, vec4(0.0, 0.0, R)));
  vec2 g = p;
  g.x -= dx + skew * (g.y - R.y * 0.5);
  vec2 uv = g / R;
  // Its edges as the texture's own (clamped), not transparent: the new picture fills the screen.
  vec4 c = as_blur13(u_new, uv, vec2(blur) / R / 2.0, 0.0);
  float co = cos(hue);
  float si = sin(hue);
  mat3 m = mat3(
    0.213 + 0.787 * co - 0.213 * si, 0.213 - 0.213 * co + 0.143 * si, 0.213 - 0.213 * co - 0.787 * si,
    0.715 - 0.715 * co - 0.715 * si, 0.715 + 0.285 * co + 0.140 * si, 0.715 - 0.715 * co + 0.715 * si,
    0.072 - 0.072 * co + 0.928 * si, 0.072 - 0.072 * co - 0.283 * si, 0.072 + 0.928 * co + 0.072 * si);
  vec4 n = vec4(clamp(m * c.rgb, vec3(0.0), vec3(c.a)), c.a) * step(0.0, uv.x) * step(uv.x, 1.0) * a;
  gl_FragColor = n + old * (1.0 - n.a);
}
