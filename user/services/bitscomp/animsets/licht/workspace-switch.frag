// Licht und Glas, workspace-switch: a circular shockwave runs out from the control that switched (u_from); behind its
// front the new workspace, ahead of it the old one, both bent by the front and the new one rippling after it, the
// front lit in the accent with a pale highlight and a red-blue tint. u_old is the last frame, u_new the live scene
// under this element; where the front has passed and the ripples have died out this draws nothing, so the live desktop
// shows as it is (the end picture is exactly the new workspace). Changed from the design: the front's end radius
// grows with the distance from u_from to the farthest corner (the design's 1650 was for its one corner origin), so it
// has left the screen at the end; its wobble is noise around a circle (the design's noise of the angle has a seam
// toward the left of u_from, which a switch from the middle would show); the two drawn scenes are the real pictures.
//
// The block between the marks is licht.frag's, word for word (licht_tests checks it): this file must not share a file
// with the other events, as a file that names the old and new pictures gets them made for every program of it (see
// licht.frag). It goes, as one delete, when the prelude has noise helpers (change request to AR, wave 66).

// --- licht helpers begin ---
const float L_PI = 3.14159265;
// The designs' second light colour and their highlight.
const vec3 L_BLUE = vec3(0.53, 0.69, 0.85);
const vec3 L_WHITE = vec3(0.85, 1.0, 0.92);
// In the light theme added light would vanish on the bright desktop, so it is laid over at this strength instead.
const float L_LIGHT = 0.6;

float l_k() {
  return R.y / 720.0;
}

// Time inputs of the noise wrap with the noise's period (289 cells, l_hash): the field stays smooth after days.
float l_wrap(float x) {
  return mod(x, 289.0);
}

// Gustavson's permutation polynomial: exact in float below 2^24, repeats every 289, no sin (whose precision drops for
// the large arguments a long-running clock gives).
float l_perm(float x) {
  return mod((34.0 * x + 1.0) * x, 289.0);
}
vec2 l_perm(vec2 x) {
  return mod((34.0 * x + 1.0) * x, 289.0);
}
vec4 l_perm(vec4 x) {
  return mod((34.0 * x + 1.0) * x, 289.0);
}

float l_hash(vec2 i) {
  i = mod(i, 289.0);
  return l_perm(l_perm(i.x) + i.y) / 289.0;
}

// Value noise (the designs' n()) with the four corners hashed at once.
float l_noise(vec2 p) {
  vec2 i = mod(floor(p), 289.0);
  vec2 f = fract(p);
  f = f * f * (3.0 - 2.0 * f);
  vec2 x = l_perm(vec2(i.x, i.x + 1.0));
  vec4 h = l_perm(x.xyxy + vec4(i.y, i.y, i.y + 1.0, i.y + 1.0)) / 289.0;
  return mix(mix(h.x, h.y, f.x), mix(h.z, h.w, f.x), f.y);
}

// n of the designs' five octaves, scaled to their range (0 to 0.97) so their thresholds still hold. The octave step is
// 2.0 (the designs' 2.03) so the sum repeats with the noise.
float l_fbm(vec2 p, int n) {
  float s = 0.0;
  float a = 0.5;
  float sum = 0.0;
  for (int i = 0; i < 5; i++) {
    if (i >= n) {
      break;
    }
    s += a * l_noise(p);
    sum += a;
    p = p * 2.0 + vec2(1.7, 9.2);
    a *= 0.5;
  }
  return s / sum * 0.96875;
}

vec3 l_tone(vec3 c, float s) {
  return 1.0 - exp(-c * s);
}

float l_dither(vec2 px, float t) {
  return (l_hash(floor(px) + floor(fract(t * 7.0) * 61.0) * 17.0) - 0.5) / 255.0;
}

// The designs' added light `c` over the real desktop: tone-mapped and dithered only where it shines (ungated the
// dither would lie as noise over every pixel); added in the dark theme, laid over in the light one.
vec4 l_lit(vec3 c, float t) {
  vec3 l = l_tone(c, 1.25);
  float m = max(l.r, max(l.g, l.b));
  l += l_dither(as_px(), t) * min(m * 64.0, 1.0);
  return u_dark > 0.5 ? vec4(l, 0.0) : vec4(l, m) * L_LIGHT;
}

vec4 l_over(vec4 top, vec4 under) {
  return top + under * (1.0 - top.a);
}
// --- licht helpers end ---

void main() {
  vec2 px = as_px();
  float k = l_k();
  vec2 q = px / k;
  vec2 o = u_from / k;
  vec2 full = R / k;
  vec2 uv = px / R;
  float pr = clamp(u_p, 0.0, 1.0);
  if (pr <= 0.0) {
    gl_FragColor = as_tap(u_old, uv, 0.0);
    return;
  }
  float far = max(max(length(o), length(o - vec2(full.x, 0.0))), max(length(o - vec2(0.0, full.y)), length(o - full)));
  float r = 1.22 * far * (1.0 - pow(1.0 - pr, 2.6));
  float dist = length(q - o);
  float f = dist - r;
  // The wobble moves the front by at most 20 design px. Ahead of the front, past 132 px of it, the bend is below
  // 0.05 design px: the old picture as it is. Behind it, past both that and the ripples' reach, nothing.
  if (f - 20.0 > 132.0) {
    gl_FragColor = as_tap(u_old, uv, 0.0);
    return;
  }
  if (f + 20.0 < min(-132.0, -240.0 * log(max(140.0 * (1.0 - pr), 1.0)))) {
    gl_FragColor = vec4(0.0);
    return;
  }
  vec2 nr = (q - o) / max(dist, 1.0);
  float f2 = f + l_fbm(nr * 6.0 + vec2(0.0, l_wrap(u_t * 2.0)), 3) * 20.0;
  float g = exp(-f2 * f2 / 2600.0) * (1.0 - pr * 0.55);
  float rip = sin(f2 * 0.075) * exp(min(f2, 0.0) / 240.0) * step(f2, 0.0) * (1.0 - pr);
  vec2 bent = (q - nr * g * 44.0 + nr * rip * 7.0) * k / R;
  // Clamped, not cut: a bent edge shows the picture's own border, never the desktop under it.
  vec4 base = mix(as_tap(u_old, bent, 0.0), as_tap(u_new, bent, 0.0), smoothstep(6.0, -6.0, f2));
  vec3 l = A * g * 0.55 + A * exp(-f2 * f2 / 140.0) * 0.7 * (1.0 - pr);
  l += vec3(0.9, 1.0, 0.95) * g * g * g * 0.25 + vec3(g * 0.04, 0.0, g * 0.09) + A * max(rip, 0.0) * 0.06;
  gl_FragColor = l_over(l_lit(l, u_t), base);
}
