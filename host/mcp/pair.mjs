// pair.mjs (MC-8b): the one-time pairing of this host with BitsOS's user-space MCP service (bitsmcp).
//   node pair.mjs <host[:port]> --expect <sha256> | --trust-first-use [--store <dir>] [--token-file <path>]
//   e.g. node pair.mjs 192.168.100.113:8766 --expect <hex from the start line> --token-file token.txt
// Makes this host's key in the store (default ~/.config/bitsos-mcp/, 0700, never in the repository) unless it
// is there, sends its certificate over the service's plain path with the token (JSON-RPC bitsos/pair), keeps
// the Mini-PC's certificate from the answer as the pin (pins/<host>.der) and tries one call over TLS. The
// service takes a pairing only while no client is paired; from then on it serves TLS only. The pairing request
// is the one plain request these tools make (mcp-call.mjs plainRequest). The Mini-PC prints its key's fingerprint at every start
// ("bitsmcp: TLS server key sha256 <hex>", also on the console mirror): --expect <hex> is needed, the
// service pairs nothing when its key is another one (checked there, so the one pairing is not spent), and
// pair.mjs checks the answer again. The pairing request crosses the LAN in plain HTTP once (the token too):
// --expect is what stops another machine answering in the Mini-PC's place. --trust-first-use pairs without it
// (a loud warning; only for a network where nothing else can answer, the QEMU scenario's own).
// MC-10: under mcp=service the pairing is the only thing plain HTTP carries, and the service pairs only after
// Georg's yes at the Mini-PC's keyboard (the dialog names this host's key): pair.mjs waits up to 5 minutes for it.
// The store defaults to bitsos-mcp/ next to the token file (BITSOS_MCP_STORE, else ~/.config/bitsos-mcp/ without
// a token file); this host's certificate names it "bitsos-desk <hostname>" (the dialog shows that name).
// The questions at the keyboard name this host's key (the pairing's line "fingerprint: <hex>", the full-access
// title "(<name>, <four groups>)"): pair.mjs prints both forms, and Georg types a code only when they are this
// host's. --expect pins only the service's key; that comparison is what keeps another machine on the LAN (one
// that has the token, or sits in the middle) from being paired and granted with his keystrokes.
// Exit code 0 paired, 1 the service refused, 2 not asked (unreachable, token, a pin is there already) or failed
// after asking; every failure after the question was sent ends with a STOP line for Georg.
import { resolve } from 'node:path';
import { connect, McpError, plainRequest, readToken } from './mcp-call.mjs';
import { deskFiles } from './token.mjs';
import { clientKey, defaultStore, fingerprint, fpShort, KeyError, pinFile, writePin } from './mcp-keys.mjs';
import { existsSync } from 'node:fs';
import { isMain } from './is-main.mjs';

const STOP = 'STOP: tell Georg to answer N to any question at the keyboard now ("Vollzugriff" too): this pairing did not end '
  + 'as it should, and another machine may have been paired in its place; unpair (host/remote-desk/README.md section 1b point 5)';

const USAGE = 'usage: node pair.mjs <host[:port]> (--expect SHA256 | --trust-first-use) [--store DIR] [--token-file F] [--gaming-pc]\n'
  + '  --expect  the fingerprint on the Mini-PC\'s start line "bitsmcp: TLS server key sha256 ..."\n'
  + '  --store   the key store (default: BITSOS_MCP_STORE, else bitsos-mcp/ next to the token file, else ~/.config/bitsos-mcp);\n'
  + '            the token from BITSOS_TOKEN or --token-file';

async function main(argv) {
  const opts = {}, rest = [];
  for (let i = 0; i < argv.length; i++) {
    if (['--store', '--token-file', '--expect'].includes(argv[i])) opts[argv[i].slice(2)] = argv[++i];
    else if (argv[i] === '--trust-first-use') opts.tofu = true;
    else if (argv[i] === '--gaming-pc') opts['gaming-pc'] = true;
    else rest.push(argv[i]);
  }
  const [host] = rest;
  if (!host || rest.length > 1 || Object.values(opts).includes(undefined)) { console.error(USAGE); return 2; }
  const files = deskFiles(opts);
  const store = opts.store ?? defaultStore(files.store);
  let asked = false;
  const failed = (code, msg) => { console.error(msg); console.error(STOP); return code; };
  try {
    const pf = pinFile(store, host);
    if (existsSync(pf)) {
      console.error(`${host} is paired already (pin ${pf}); to pair again remove that file first (and \\BITSOS2\\mcp\\paired\\ on the Mini-PC's stick: the service takes one pairing only)`);
      return 2;
    }
    if (!opts.expect && !opts.tofu) {
      console.error(`--expect <sha256> is needed: the fingerprint from the Mini-PC's start line "bitsmcp: TLS server key sha256 ..." (console or console mirror); --trust-first-use pairs without it\n${USAGE}`);
      return 2;
    }
    if (!opts.expect) console.error('WARNING: pairing without --expect: whatever answers at this address is trusted from now on; compare the key printed below with the Mini-PC\'s start line');
    const token = readToken(files.token);
    const me = clientKey(store, { make: true });
    const mine = fingerprint(me.der);
    console.log(`${me.made ? 'made' : 'using'} this host's key: sha256 ${mine} (${resolve(store)})`);
    console.log(`the questions at the keyboard name this host's key: ${fpShort(mine)} (the pairing's line "fingerprint: ${mine.slice(0, 16)}...", the full-access title "(..., ${fpShort(mine)})"); Georg types the code only when it is this key, else N`);
    console.log('pairing; under mcp=service Georg confirms it at the Mini-PC\'s keyboard (up to 5 minutes)');
    let r;
    asked = true;
    try {
      r = await plainRequest(host, token, 'bitsos/pair', { certificate: me.der.toString('base64'), ...(opts.expect ? { expect: opts.expect } : {}) }, 310000);
    } catch (e) {
      if (e instanceof McpError && e.kind === 'answer') return failed(1, `the service refused the pairing: ${e.message}`);
      throw e;
    }
    const server = Buffer.from(String(r?.server_certificate ?? ''), 'base64');
    const fp = fingerprint(server);
    if (!server.length || fp !== r.server_fingerprint) return failed(2, `the answer carries no usable server key: ${JSON.stringify(r)}`);
    if (r.paired !== mine) return failed(2, `the service paired ${r.paired}, not this host's key ${mine}`);
    if (opts.expect && opts.expect.toLowerCase() !== fp) {
      return failed(2, `REFUSED: the service's key is sha256 ${fp}, not the expected ${opts.expect}; nothing pinned. Something else may answer at ${host}.`);
    }
    const f = writePin(store, host, server);
    console.log(`paired. the Mini-PC's key: sha256 ${fp} (pinned in ${f}); compare it with its start line "bitsmcp: TLS server key sha256 ..."`);
    const s = await connect(host, { token, tls: store, grantWaitMs: 0 });

    const list = await s.request('tools/list', {});
    console.log(`over TLS: ${s.url} answers, ${list?.tools?.length ?? 0} tools`);
    console.log(`from now: the tools with --tls ${resolve(store)}; the service's plain HTTP is off`);
    return 0;
  } catch (e) {
    if (!(e instanceof McpError || e instanceof KeyError)) { if (asked) console.error(STOP); throw e; }
    return asked ? failed(2, e.message) : (console.error(e.message), 2);
  }
}

if (isMain(import.meta.url)) process.exitCode = await main(process.argv.slice(2));
