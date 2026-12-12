// Absicht: Claude's ring (Details.dc.html "CLAUDE-RING", ring.rs keeps its sprite's faint outer ring).
//   ring-top, ring-side  the dashed ring (radius 17, width 3 of the 48 px box u_rect) with its stroke glow, turning
//                        per state: idle 60 s, listening 4 s, thinking 1.2 s, working 3 s, waiting stands; and the
//                        core (80 % of the state's colour), listening's breathing 1.5 px about its radius in 1.2 s
//   feld                 Claude's small ring in the Feld pill breathing (.breathe, 3.4 s)
// Per state in the 48 px box, dash on/off and core radius: idle 70/37 4, listening 106/1 7, thinking 20/10 4,
// working 50/8 6, waiting 106/1 5 (design v2's still table, ring.rs `spec`: a set is data and draws its own).
// u_t is 0 at Bewegung aus: every ring at its start, the core at its radius.
void main() {
  vec2 p = as_px();
  vec2 q = p - (u_rect.xy + u_rect.zw * 0.5);
  float d = length(q);
  if (u_part == PART_FELD) {
    float s = as_there_and_back(u_t, 3.4, 1.0, 1.12);
    float a = as_there_and_back(u_t, 3.4, 0.95, 0.55);
    float r0 = u_rect.z * 0.5;
    float sd = abs(d - r0 * s) - r0 * 2.4 / 9.0 * 0.5;
    gl_FragColor = vec4(A * a, a) * clamp(0.5 - sd, 0.0, 1.0);
    return;
  }
  if (u_part != PART_RING_TOP && u_part != PART_RING_SIDE) {
    gl_FragColor = vec4(0.0);
    return;
  }
  float k = u_rect.z / 48.0;
  vec2 dash = vec2(70.0, 37.0);
  float turn = 60.0;
  float core = 4.0;
  if (u_state == STATE_LISTEN) {
    dash = vec2(106.0, 1.0);
    turn = 4.0;
    core = 7.0 + 1.5 * sin(6.2831853 * u_t / 1.2);
  } else if (u_state == STATE_THINK) {
    dash = vec2(20.0, 10.0);
    turn = 1.2;
  } else if (u_state == STATE_ACT) {
    dash = vec2(50.0, 8.0);
    turn = 3.0;
    core = 6.0;
  } else if (u_state == STATE_WAIT) {
    dash = vec2(106.0, 1.0);
    turn = 0.0;
    core = 5.0;
  }
  float phase = turn > 0.0 ? fract(u_t / turn) : 0.0;
  float r = 17.0 * k;
  float width = 3.0 * k;
  float on = dash.x * k;
  float off = dash.y * k;
  float glow = 2.5 * k * min(u_glow / 0.18, 2.0);
  float around = 6.2831853 * r;
  float n = max(floor(around / (on + off) + 0.5), 1.0);
  float per = around / n;
  float len = on * per / (on + off);
  float s = fract(atan(q.x, -q.y) / 6.2831853 - phase + 1.0) * around;
  float along = abs(mod(s, per) - len * 0.5) - len * 0.5;
  float across = abs(d - r) - width * 0.5;
  float sd = length(max(vec2(along, across), vec2(0.0))) + min(max(along, across), 0.0);
  float stroke = clamp(0.5 - sd, 0.0, 1.0);
  float halo = glow > 0.0 ? 0.35 * exp(-max(sd, 0.0) * max(sd, 0.0) / (2.0 * glow * glow)) : 0.0;
  vec4 ring = u_color * max(stroke, halo);
  vec4 middle = u_color * 0.8 * clamp(0.5 - (d - core * k), 0.0, 1.0);
  gl_FragColor = ring + middle * (1.0 - ring.a);
}
