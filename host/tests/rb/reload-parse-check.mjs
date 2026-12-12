// Which reload_info answers reload.mjs takes for a new start (host/mcp/reload-parse.mjs), checked offline against
// the kernel's own format strings in crates/kexec/src/tool.rs: a changed wording there turns this red, not the
// next Reload into a wait that never sees a new counter. Run by rb/15-reload-parser.sh.
import { readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { cameBack, counterOf } from '../../mcp/reload-parse.mjs';

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..', '..');
const TOOL = 'crates/kexec/src/tool.rs';
const src = readFileSync(join(ROOT, TOOL), 'utf8');

function red(why) {
  console.error(`RED: reload parse: ${why}`);
  process.exit(1);
}

// One line of reload_info as the kernel formats it: the format string's line that starts with `start`.
function kernelLine(start) {
  const m = src.match(new RegExp(`"(${start}[^"\\\\]*)\\\\n`));
  if (!m) red(`${TOOL} has no reload_info line starting '${start.replaceAll('\\', '')}': the kernel's wording changed, change reload-parse.mjs with it`);
  return m[1];
}
const counterLine = kernelLine('reload counter \\{\\}');
const unknownLine = kernelLine('unknown: ');
const said = (n, isError = false) => ({ counter: counterOf({ text: `${counterLine.replace('{}', n)}\nTSC now 1 Hz\n`, isError }) });
const old = said(0);
const checks = [
  [old.counter === 0, 'the counter is read from the kernel\'s line'],
  [said(12).counter === 12, 'a counter of two digits'],
  [!cameBack(old, { counter: counterOf({ text: 'MCP is stopping: the kernel reloads', isError: false }) }), 'a text without the counter is not yet the new start'],
  [!cameBack(old, said(1, true)), 'an error answer is not yet the new start'],
  [!cameBack(old, said(0)), 'the old counter is the old start'],
  [cameBack(old, said(1)), 'a new counter is the new start'],
  [!cameBack({ counter: null }, { counter: counterOf({ text: `${unknownLine}\n`, isError: false }) }), 'no counter on either side is no start'],
];
const bad = checks.filter(([ok]) => !ok).map(([, what]) => what);
if (bad.length) red(bad.join('; '));
console.log(`reload parse: ${checks.length} of ${checks.length} green against ${TOOL}`);
