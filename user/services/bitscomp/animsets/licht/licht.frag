// Licht und Glas (id licht): Georg's design shaders of 18.11. (plan/spec/animation-sets/licht/) on the real inputs.
// One file serves seven events, each section under its EVENT_ define, with one set of helpers. The workspace switch has
// a file of its own: a file that names the old and new pictures gets them made for every program of it, and the
// boot's leave would then draw the desktop a second time each frame for nothing. That file carries the helper block
// between the two marks below word for word (licht_tests checks it) until the prelude has noise helpers.
//
// Lengths are the designs' 1280 x 720 canvas times l_k() (R.y / 720), not u_scale (the 1920 x 1080 board), so a
// preview card, whose R is its own size, shows the same picture smaller. The designs' invented ground, stand-in
// windows, bars, dock and cards are gone: the real desktop lies under the output and the real pictures are in it.
// Only the light a design adds is tone-mapped (l_lit), never a real picture.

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

// Halos follow Georg's Leuchten (theme.glow): 1 at its default in either theme.
float l_glow() {
  return clamp(u_glow / mix(0.14, 0.18, u_dark), 0.0, 2.0);
}

// Distance (output px) to the nearest edge of this element's area that is not the output's own edge: light fades to
// 0 there, so set.json's reach never cuts it and stays free to change.
float l_edge(vec2 px) {
  vec2 lo = u_area.xy - u_origin;
  vec2 hi = lo + u_area.zw;
  float far = 1e6;
  float dl = lo.x <= 0.5 ? far : px.x - lo.x;
  float dr = hi.x >= R.x - 0.5 ? far : hi.x - px.x;
  float dt = lo.y <= 0.5 ? far : px.y - lo.y;
  float db = hi.y >= R.y - 0.5 ? far : hi.y - px.y;
  return min(min(dl, dr), min(dt, db));
}

#if defined(EVENT_AMBIENT)
// ambient (part ground only; map, mark and headline are not in the design and keep the still look, A-4): the
// design's filament field, warped fbm contour lines tinted between the accent and blue, flowing with T. Over the
// wallpaper, under bars and windows. The design's 25 octaves are 7 here (warp 1 + 1, lines 4, tint 1, strength 1),
// as the whole output is drawn every refresh: the lines keep their detail, the warp bends more smoothly. At Bewegung
// aus T is 0: one still field.
void main() {
  vec2 q = as_px() / l_k();
  float t = T;
  vec2 w = vec2(l_fbm(q * 0.0035 + l_wrap(t * 0.06), 1), l_fbm(q * 0.0035 - l_wrap(t * 0.05) + 4.0, 1));
  float f = l_fbm(q * 0.0042 + w * 1.9 + vec2(l_wrap(t * 0.03), l_wrap(t * 0.05)), 4);
  float fil = pow(1.0 - abs(sin(f * 15.0)), 12.0);
  vec3 tint = mix(A, L_BLUE, smoothstep(0.3, 0.8, l_fbm(q * 0.002 + l_wrap(t * 0.04), 1)));
  gl_FragColor = l_lit(tint * fil * (0.25 + 0.45 * l_fbm(q * 0.002 - l_wrap(t * 0.07), 1)), t);
}

#elif defined(EVENT_FOCUS)
// focus: the design's rim with its running light (two lobes, the second at half strength) and the outer halo,
// coming around the focused window as the one before loses it. Dropped: the base rim every window has in the design
// (the still look draws window borders), the halo's tint over the window's inside (it would tint the program's
// content), the frost window and the per-window phase of the light. The light runs at the design's speed during the
// 250 ms way in and then stands (spec section 2: idle-cheap, section 3: an idle desktop draws no frames); the design
// let it run on. The picture standing at u_p 1 (also at Bewegung aus) reads no time, so it is still. Focus moving on
// mid-way goes on from the picture it cut: the window before keeps the light it had (u_prev_p) and its light stands;
// a window that cut play was still fading out is not handed on (spec 7.4) and loses its rest of light at once.
vec3 l_focus(vec2 px, vec4 r, float foc, float run_p, float k) {
  if (foc <= 0.0 || r.z <= 0.0 || r.w <= 0.0) {
    return vec3(0.0);
  }
  vec2 c = r.xy + r.zw * 0.5;
  vec2 h = r.zw * 0.5;
  float sd = as_rbox(px, c, h, min(u_radius.x, min(h.x, h.y))) / k;
  if (sd < -10.0) {
    return vec3(0.0);
  }
  vec2 dd = (px - c) / h;
  float ang = atan(dd.y, dd.x);
  float head = 2.2 * 0.25 * run_p; // the design's 2.2 rad/s over the 250 ms way in
  float da = abs(mod(ang - head + L_PI, 2.0 * L_PI) - L_PI);
  float db = abs(mod(ang - head, 2.0 * L_PI) - L_PI);
  float run = exp(-da * da * 3.0) + exp(-db * db * 3.0) * 0.5;
  vec3 l = A * exp(-abs(sd) / 1.5) * foc * (0.45 + 1.9 * run);
  l += A * exp(-max(sd, 0.0) / 60.0) * 0.22 * foc * smoothstep(-3.0, 0.0, sd) * l_glow();
  return l;
}

void main() {
  vec2 px = as_px();
  float k = l_k();
  float foc = smoothstep(0.0, 1.0, clamp(u_p, 0.0, 1.0));
  float was = smoothstep(0.0, 1.0, clamp(u_prev_p, 0.0, 1.0));
  vec3 l = l_focus(px, u_rect, foc, u_p, k) + l_focus(px, u_prev, (1.0 - foc) * was, u_prev_p, k);
  gl_FragColor = l_lit(l * smoothstep(0.0, 70.0 * k, l_edge(px)), u_p);
}

#elif defined(EVENT_NOTICE)
// notice: the real card (a pill under the address bar, chrome_draw::notice) slides in with the design's spring, its
// glass rim flaring and a light band sweeping it; on its way out its last picture rises 10 design px and fades. While
// it stands (u_p 1, also at Bewegung aus) the card draws itself and this draws nothing. Changed: the slide is 110
// design px with a fade-in (the design's 470 came from beyond the screen's edge; the card is not at one), the band
// sweeps within the way in (the design ran it on while the card stood), the accent dot and the frost are dropped
// (the real card has its text and its own border there).
const float L_NOTICE_IN = 0.28; // set.json's notice "ms": u_t past it is the way out (u_p alone runs 1 to 0 there)

void main() {
  if (u_p >= 1.0) {
    gl_FragColor = vec4(0.0);
    return;
  }
  vec2 px = as_px();
  float k = l_k();
  vec2 c = u_rect.xy + u_rect.zw * 0.5;
  vec2 h = u_rect.zw * 0.5;
  float rad = u_rect.w * 8.0 / 30.0; // chrome_draw::notice: radius 8 of its 30 high
  if (u_t > L_NOTICE_IN + 0.02) {
    float o = smoothstep(0.0, 1.0, 1.0 - u_p);
    vec2 q = px + vec2(0.0, o * 10.0 * k);
    // The last picture is a cut of the screen: the pill's shape keeps what lay beside its corners out.
    float mask = clamp(0.5 - as_rbox(q, c, h, rad), 0.0, 1.0);
    gl_FragColor = as_pick(u_win, as_uv(q, u_rect)) * mask * (1.0 - o);
    return;
  }
  float si = clamp(u_p, 0.0, 1.0);
  float sp = 1.0 - pow(1.0 - si, 3.0) + 0.04 * sin(si * 9.0) * (1.0 - si);
  vec2 q = px - vec2((1.0 - sp) * 110.0 * k, 0.0);
  float a = smoothstep(0.0, 0.35, si);
  float nsd = as_rbox(q, c, h, rad);
  vec4 card = as_pick(u_win, as_uv(q, u_rect)) * clamp(0.5 - nsd, 0.0, 1.0) * a;
  nsd /= k;
  vec3 l = A * exp(-abs(nsd) / 1.4) * 0.9 * (1.0 - si);
  float s2 = clamp((si - 0.3) / 0.7, 0.0, 1.0);
  vec2 n = normalize(vec2(1.0, -0.8));
  float ext = 1.48 * (h.x * abs(n.x) + h.y * abs(n.y)) / k;
  float band = dot((q - c) / k, n) - mix(-ext, ext, s2);
  l += L_WHITE * exp(-band * band / 600.0) * smoothstep(1.2, -1.2, nsd) * 0.22 * (1.0 - s2) * step(0.001, s2);
  gl_FragColor = l_over(l_lit(l * a * smoothstep(0.0, 50.0 * k, l_edge(px)), u_t), card);
}

#elif defined(EVENT_WINDOW_OPEN)
// window-open: the field's filaments are pulled to the window, which forms from 88 % with a spring as the design's
// glass, a bright rim thins, an outer glow swells and a light band sweeps across. The real window (u_win, its own
// elements held out of the frame) is the glass and the content: it scales about its middle and fades in on the
// design's glass ramp. Changed: the pull reaches 200 design px (the design's 330 is more than a set may draw outside
// a window) and fades to 0 at the area's edge; the rim ends at 0 (the design's loop held it while the real window
// stands as itself at the end); the field has 6 octaves (warp 1 + 1, lines 4) of the design's 15, as a maximised
// window is the whole output; the design's backdrop, frost shimmer, title bar, content bars and dot are the real
// window's. As in the design the forming glass covers the field inside it (93 % once it has formed): the real
// window's content shows clean, not under the lines. Its shadow comes when the open ends (the runner holds it).
void main() {
  vec2 px = as_px();
  float k = l_k();
  float p = clamp(u_p, 0.0, 1.0);
  float e = 1.0 - pow(1.0 - p, 3.0);
  float sp = e + 0.05 * sin(p * 10.0) * (1.0 - p);
  float s = mix(0.88, 1.0, sp);
  vec2 c = u_rect.xy + u_rect.zw * 0.5;
  vec2 h = u_rect.zw * 0.5 * s;
  float sd = as_rbox(px, c, h, min(u_radius.x * s, min(h.x, h.y))) / k;
  float inside = smoothstep(1.5, -1.5, sd);
  float m = smoothstep(0.12, 0.55, p);
  vec4 win = as_pick(u_win, as_uv(c + (px - c) / s, u_rect)) * m;
  float d = max(sd, 0.0);
  float edge = smoothstep(0.0, 100.0 * k, l_edge(px));
  float att = exp(-d / (26.0 + 200.0 * (1.0 - p))) * (1.0 - smoothstep(0.5, 1.0, p)) * edge;
  vec3 l = vec3(0.0);
  if (att > 0.004) {
    vec2 q = px / k;
    vec2 w = vec2(l_fbm(q * 0.0042 + l_wrap(T * 0.14), 1), l_fbm(q * 0.0042 - l_wrap(T * 0.11) + 5.2, 1));
    float f = l_fbm(q * 0.0058 + w * 2.4 + vec2(0.0, l_wrap(T * 0.25)), 4);
    float fil = pow(1.0 - abs(sin(f * 19.0)), 11.0);
    float fil2 = pow(1.0 - abs(sin(f * 7.0 + 1.3)), 6.0);
    // The design's mix(col, glass, m * .93) after the field, with the real window as the glass.
    float cover = 1.0 - inside * m * 0.93;
    l += A * (fil * 1.9 + fil2 * 0.35) * att * (1.3 - inside * 0.7) * cover;
    l += mix(A, L_BLUE, 0.5) * fil * att * 0.35 * cover;
  }
  float rim = exp(-abs(sd) / (1.1 + 9.0 * (1.0 - e))) * (0.3 + 1.8 * (1.0 - e));
  l += A * rim * smoothstep(0.0, 0.18, p) * (1.0 - smoothstep(0.7, 1.0, p));
  l += A * exp(-d / 80.0) * 0.35 * sin(L_PI * clamp(p * 1.15, 0.0, 1.0)) * l_glow() * edge;
  float sb = clamp((p - 0.3) / 0.65, 0.0, 1.0);
  vec2 n = normalize(vec2(1.0, -0.55));
  float ext = 1.58 * (h.x * abs(n.x) + h.y * abs(n.y)) / k;
  float band = dot((px - c) / k, n) - mix(-ext, ext, sb);
  l += L_WHITE * exp(-band * band / 2200.0) * inside * m * 0.16 * (1.0 - sb) * step(0.0001, sb);
  gl_FragColor = l_over(l_lit(l, u_t), win);
}

#elif defined(EVENT_WINDOW_CLOSE)
// window-close: the window's last picture turns into accent light as it shrinks and flies to its chip (u_to) with a
// trail, then a ripple and a flash ring out where it landed, the chip's outline lit. A closed window has no chip: it
// collapses at its own middle (u_to's 0 x 0). Changed: the design's 340 ms flight and 700 ms ripple share the 350 ms
// (flight 0 to 0.6, ripple from 0.57, so it starts 10 ms before the flight ends as in the design) and the ripple
// fades out by the end; the lens that bent the desktop around the flying window is left out, as this event is handed
// no picture of the desktop under it; the design's stand and loop before and after are dropped.
float l_seg(vec2 p, vec2 a, vec2 b) {
  vec2 pa = p - a;
  vec2 ba = b - a;
  float bb = dot(ba, ba);
  float f = bb > 1e-6 ? clamp(dot(pa, ba) / bb, 0.0, 1.0) : 0.0;
  return length(pa - ba * f);
}

void main() {
  vec2 px = as_px();
  float k = l_k();
  float edge = smoothstep(0.0, 100.0 * k, l_edge(px));
  vec2 c0 = u_rect.xy + u_rect.zw * 0.5;
  vec2 ic = u_to.xy + u_to.zw * 0.5;
  float pf = clamp(u_p / 0.6, 0.0, 1.0);
  vec3 l = vec3(0.0);
  vec4 win = vec4(0.0);
  if (pf < 1.0) {
    float e = pf * pf * (3.0 - 2.0 * pf);
    vec2 c = mix(c0, ic, pow(e, 1.7));
    // The design's 2 px least size comes with e, so the first frame is the window exactly where it stood.
    vec2 h = u_rect.zw * 0.5 * pow(1.0 - e, 1.5) + 2.0 * k * e;
    float sd = as_rbox(px, c, h, min(mix(u_radius.x, 2.0 * k, e), min(h.x, h.y))) / k;
    float ins = smoothstep(1.2, -1.2, sd);
    float g = smoothstep(0.0, 0.6, e);
    win = as_pick(u_win, (px - c) / (2.0 * h) + 0.5) * ins * (1.0 - g);
    l += A * mix(0.6, 7.0, e) * g * ins;
    l += A * exp(-max(sd, 0.0) / (10.0 + 40.0 * e)) * (0.4 + 2.0 * e) * l_glow();
    float tr = l_seg(px, c0, c) / k;
    float arc = sin(L_PI * e);
    l += A * exp(-tr / (3.0 + 8.0 * (1.0 - e))) * 0.9 * arc;
    l += mix(A, L_BLUE, 0.5) * exp(-tr / 30.0) * 0.25 * arc;
  }
  float tn = clamp((u_p - 0.57) / 0.43, 0.0, 1.0);
  if (tn > 0.0) {
    float t2 = tn * 700.0;
    float env = 1.0 - smoothstep(0.75, 1.0, tn);
    float rr = length(px - ic) / k;
    float rw = t2 * 0.42;
    l += A * exp(-(rr - rw) * (rr - rw) / 50.0) * exp(-t2 / 240.0) * 1.4 * env;
    l += A * exp(-rr / 26.0) * exp(-t2 / 160.0) * 3.0 * env;
    if (u_to.z * u_to.w > 0.0) {
      vec2 th = u_to.zw * 0.5;
      float icd = as_rbox(px, ic, th, min(u_radius.y, min(th.x, th.y))) / k;
      l += A * exp(-abs(icd) / 2.0) * exp(-t2 / 420.0) * 1.6 * env;
    }
  }
  gl_FragColor = l_over(l_lit(l * edge, u_t), win);
}

#elif defined(EVENT_ASSISTANT)
// assistant: the design's presence, shrunk to Claude's ring (its orb of 118 design px at radius 15 of the ring's
// 48 px box, everything around it in step): the swirling core with its fresnel rim and highlight, the white ring and
// the accent dot on it, the halo, the filament band and the ten orbiting motes, breathing. In the state's colour
// (u_color, warm when waiting). The states change strength, not speed or time, so nothing jumps when the state
// changes: idle and waiting are fainter (waiting in its warm colour), thinking has brighter veins, working a stronger
// band and motes, listening breathes with the voice level (u_level, 0 until bitscomp has an audio meter). The design
// has no states of its own. In the Feld pill only the design's breathing
// dot with its halo (the orb would be a blur at that size). Dropped: the look cone (it reaches a window across the
// screen, far outside a ring's area, and u_look is the ring's own place for now), the stand-in windows, the ground.
void main() {
  vec2 px = as_px();
  vec2 c = u_rect.xy + u_rect.zw * 0.5;
  vec3 col = u_color.rgb;
  float t = u_t;
  float v = pow(0.5 + 0.5 * sin(t * 6.1) * sin(t * 2.3 + 1.0), 1.4);
  if (u_state == STATE_LISTEN) {
    v = max(v, u_level);
  }
  float faint = u_state == STATE_IDLE || u_state == STATE_WAIT ? 1.0 : 0.0;
  float act = u_state == STATE_ACT ? 1.0 : 0.0;
  float think = u_state == STATE_THINK ? 1.0 : 0.0;
  float edge = smoothstep(0.0, 0.2 * u_rect.z, l_edge(px));
  if (u_part == PART_FELD) {
    float sf = u_rect.z * 0.5 / 16.0;
    float dsd = length(px - c) / sf - 9.5 - v * 2.0;
    vec4 dot_ = vec4(l_tone(col * 1.5, 1.2), 1.0) * smoothstep(1.0 / sf, -1.0 / sf, dsd);
    vec3 l = col * exp(-max(dsd, 0.0) / 12.0) * 0.8 * l_glow();
    gl_FragColor = l_over(l_lit(l * edge, t), dot_);
    return;
  }
  // ring-top and ring-side
  float s = 15.0 / 118.0 * u_rect.z / 48.0;
  // One output pixel in design px: edges and motes are never thinner, so they do not flicker at this size.
  float fw = 1.0 / s;
  vec2 d = (px - c) / s;
  float r = length(d);
  float rc = 118.0 + v * 9.0;
  vec3 l = col * 0.07 * exp(-r / 300.0);
  // The preview's ring may sit with its middle on a pixel's: atan(0, 0) is undefined.
  float fn = l_fbm(vec2(atan(d.y, d.x + 1e-4) * 2.2 + l_wrap(t * 0.12), r * 0.011 - l_wrap(t * 0.85)), 5);
  float fl = pow(1.0 - abs(sin(fn * 13.0)), 9.0);
  float bx = (r - (rc + 46.0 + 36.0 * v)) / (52.0 + 34.0 * v);
  float band = exp(-bx * bx) * mix(1.0, 0.6, faint) * (1.0 + 0.5 * act);
  l += col * fl * band * 1.5 + mix(col, L_BLUE * u_color.a, 0.6) * fl * band * 0.4;
  l += col * exp(-max(r - rc, 0.0) / (26.0 + 18.0 * v)) * 0.45 * l_glow();
  vec4 base = vec4(0.0);
  if (r < rc + fw + 1.0) {
    vec2 uv = d / rc;
    float z = sqrt(max(0.0, 1.0 - dot(uv, uv)));
    vec2 sw = uv * 2.2 / (z + 0.35);
    float s1 = l_fbm(sw + vec2(l_wrap(t * 0.32), -l_wrap(t * 0.21)) + l_fbm(sw * 1.6 - l_wrap(t * 0.27), 5) * 1.4, 5);
    float vein = pow(1.0 - abs(sin(s1 * 16.0)), 7.0);
    vec3 core = mix(vec3(0.015, 0.045, 0.032), col * 0.75, smoothstep(0.38, 0.85, s1)) * (0.3 + 0.7 * z);
    core += col * vein * 0.9 * (0.4 + 0.6 * z) * (0.7 + 0.6 * v) * (1.0 + 0.6 * think);
    float fres = pow(1.0 - z, 2.6);
    core += col * fres * 1.25 + L_BLUE * u_color.a * fres * 0.25;
    core += L_WHITE * pow(max(dot(vec3(uv, z), normalize(vec3(-0.45, -0.55, 0.75))), 0.0), 36.0) * 0.55;
    base = vec4(l_tone(core, 1.2), 1.0) * smoothstep(rc + fw, rc - fw, r);
  }
  l += col * exp(-abs(r - rc) / 4.5) * 0.9;
  float ring = abs(r - 44.0) - 3.6;
  vec4 white = vec4(0.93, 0.96, 0.94, 1.0) * smoothstep(fw, -fw, ring) * 0.92;
  l += vec3(0.93, 0.96, 0.94) * exp(-max(ring, 0.0) / 5.0) * 0.18;
  float dsd = length(d - vec2(31.0, -31.0)) - 9.5 - v * 2.0;
  vec4 dot_ = vec4(l_tone(col * 1.5, 1.2), 1.0) * smoothstep(fw, -fw, dsd);
  l += col * exp(-max(dsd, 0.0) / 12.0) * 0.8;
  float mk = mix(1.0, 0.6, faint) * (1.0 + 0.5 * act);
  float mw = max(2.2, fw);
  for (int i = 0; i < 10; i++) {
    float fi = float(i);
    float ang = t * (0.35 + fi * 0.06) + fi * 0.63;
    float rr = rc + 64.0 + 26.0 * sin(t * 0.7 + fi * 1.7);
    float dm = length(d - vec2(cos(ang), sin(ang) * 0.42) * rr);
    l += col * (exp(-dm / mw) * 1.4 + exp(-dm / 14.0) * 0.12) * mk;
  }
  base = l_over(dot_, l_over(white, base));
  gl_FragColor = l_over(l_lit(l * edge * mix(1.0, 0.75, faint), t), base);
}

#elif defined(EVENT_BOOT)
// boot: the start screen and its leave, the one program that paints its own ground (it is the start screen): the
// dark ground, three aurora curtains drawn toward the middle as the start goes on, the ring that fills with the real
// progress and its bright head; when the desktop is ready the accent dot lights with a burst and the screen fades to
// the desktop. At u_progress 0, u_t 0 and u_p 0 this is the set's still start picture (boot.png), so it reads no
// picture, no theme colour but A, and neither u_dark nor u_glow: the kernel's picture and the first frame are one.
// Changed: the design's fade-in from black is dropped (it would make the still picture black and the hand-over a
// jump); the ring shows the real progress, but grows at most 1 per second of u_t, so a start that is already far when
// bitscomp takes over fills from the still picture instead of jumping (at Bewegung aus u_t is 0: the ring stands
// unlit until the desktop is ready); the leave (900 ms, the design's ring-full to dark) completes the ring within its
// first 270 ms; the curtains have 7 octaves of the design's 50 (tint 1, and per curtain its line 1, width 1, rays 1
// only where it shines), as the whole output is drawn every refresh.
void main() {
  vec2 px = as_px();
  float k = l_k();
  vec2 q = px / k;
  vec2 c = vec2(R.x * 0.5 / k, 300.0);
  float t = u_t;
  float lp = clamp(u_p, 0.0, 1.0);
  float ms = 2500.0 + lp * 900.0;
  float shown = max(min(u_progress, t), smoothstep(0.0, 0.3, lp));
  float pr = shown * shown * (3.0 - 2.0 * shown) * 0.15 + shown * 0.85;
  vec2 d = q - c;
  float r = length(d);
  vec2 qw = q + (c - q) * 0.3 * pr * exp(-r / 650.0);
  vec3 col = mix(vec3(0.022, 0.034, 0.028), vec3(0.045, 0.066, 0.056), exp(-r / 600.0));
  vec3 a1 = mix(A, L_BLUE, smoothstep(0.35, 0.75, l_fbm(qw * 0.0025 + l_wrap(t * 0.05), 1)));
  vec3 a2 = mix(L_BLUE, vec3(0.89, 0.74, 0.37), 0.35);
  for (int i = 0; i < 3; i++) {
    float fi = float(i);
    float y0 = 230.0 + fi * 90.0 +
               (l_fbm(vec2(qw.x * 0.0022 + l_wrap(t * 0.07) + fi * 3.1, l_wrap(t * 0.12) + fi), 1) - 0.5) * 300.0;
    float wdt = 40.0 + 50.0 * l_fbm(qw * 0.004 + vec2(l_wrap(t * 0.1), fi), 1);
    float y = (qw.y - y0) / wdt;
    float cur = exp(-y * y);
    // Below 0.005 the rays add less than one step of 255: they are not worked out there.
    float ray = 0.0;
    if (cur > 0.005) {
      ray = l_fbm(vec2(qw.x * 0.03 + l_wrap(t * 0.6) + fi * 5.0, qw.y * 0.003), 1);
      ray = ray * ray * 1.6;
    }
    vec3 cc = i == 1 ? a2 : a1;
    col += cc * cur * (0.18 + 0.75 * ray) * (0.35 + 0.9 * pr) * (i == 2 ? 0.6 : 1.0);
  }
  float ring = abs(r - 74.0) - 6.0;
  float ang = atan(d.x, -d.y);
  float fr = ang / (2.0 * L_PI) + (ang < 0.0 ? 1.0 : 0.0);
  float lit = smoothstep(fr - 0.004, fr + 0.004, pr);
  float rm = smoothstep(1.0, -1.0, ring);
  col = mix(col, vec3(0.10, 0.135, 0.12), rm * (1.0 - lit));
  col = mix(col, vec3(0.93, 0.97, 0.95), rm * lit);
  col += A * exp(-max(ring, 0.0) / 18.0) * 0.7 * lit;
  col += A * exp(-abs(ring) / 3.0) * 0.25;
  float ha = pr * 2.0 * L_PI;
  float hd = length(q - (c + vec2(sin(ha), -cos(ha)) * 74.0));
  float head = step(0.002, pr) * (1.0 - step(0.998, pr));
  col += vec3(0.9, 1.0, 0.95) * exp(-hd / 7.0) * 1.8 * head + A * exp(-hd / 30.0) * 0.6 * head;
  float ds = smoothstep(2500.0, 2650.0, ms);
  float dl = length(q - (c + vec2(52.0, -52.0)));
  col = mix(col, A * 1.4, smoothstep(1.0, -1.0, dl - 15.0 * ds) * ds);
  float burst = smoothstep(2500.0, 2560.0, ms) * (1.0 - smoothstep(2560.0, 3050.0, ms));
  col += A * exp(-dl / (18.0 + 140.0 * smoothstep(2500.0, 3000.0, ms))) * burst * 2.0;
  col += A * exp(-r / 220.0) * burst * 0.25;
  float fade = 1.0 - smoothstep(3050.0, 3400.0, ms);
  gl_FragColor = vec4(l_tone(col, 1.2) + l_dither(px, t), 1.0) * fade;
}

#else
// An event set.json maps here without a section of its own: the set does not compile and is refused whole.
#error licht.frag has no section for this event
#endif
