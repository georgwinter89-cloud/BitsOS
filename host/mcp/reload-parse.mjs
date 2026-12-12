// reload-parse.mjs (V2): how reload.mjs reads the kernel's reload_info answer (crates/kexec/src/tool.rs).
// host/tests/rb/reload-parse-check.mjs checks it against that file's own format strings.

// reload_info's answer -> the Reload counter it names, or null (an error answer, a text without it).
export function counterOf(info) {
  const m = info.isError ? null : info.text.match(/reload counter (\d+)/);
  return m ? Number(m[1]) : null;
}

// Whether an answer comes from a new start: only a counter that is there and differs from the old one. The old
// kernel, quiescing under host load, answered reload_info without the counter once; taking null for "moved" asked
// it again and judged the old start as the new one (gx/10-boot, W61 gate: "Reload counter 0, not 1").
export function cameBack(before, f) {
  return f.counter !== null && f.counter !== before.counter;
}
