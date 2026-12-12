// Absicht, variant title (as a window opening; Boot.dc.html's tA title reveal): the window's picture comes out of a
// blur of 14 px, its letter spacing (here its width) from 1.35 to 1 about its middle, its opacity from 0 to 1. u_p
// runs the entry curve. The blur is one pass of 13 taps (the reveal's two passes were for a still word).
void main() {
  vec2 p = as_px();
  float e = u_p;
  float sigma = 14.0 * u_scale * (1.0 - e);
  float stretch = mix(1.35, 1.0, e);
  vec2 c = u_rect.xy + u_rect.zw * 0.5;
  vec4 at = vec4(c.x - u_rect.z * 0.5 * stretch, u_rect.y, u_rect.z * stretch, u_rect.w);
  vec2 uv = as_uv(p, at);
  gl_FragColor = as_blur13(u_win, uv, vec2(sigma) / at.zw, 1.0) * e;
}
