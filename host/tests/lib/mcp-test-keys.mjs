// mcp-test-keys.mjs <dir> (wave 65, MA): the keys of the QEMU test images, made once per build tree by
// `cargo xtask image --test-pairing` (host/xtask/src/test_pairing.rs), never for a real machine:
//   client.key, client.crt, pins/127.0.0.1.der   the scenarios' key store (mcp-keys.mjs's layout; every scenario
//                                                reaches its QEMU at 127.0.0.1, so one pin serves them all)
//   stick/server.key, stick/server.crt           bitsmcp's key as \BITSOS2\mcp\ holds it (PKCS#8 DER, DER)
//   stick/paired/first.der, stick/confirmed      the client paired and confirmed, as a pairing with Georg's yes
//                                                leaves them (bitsmcp's keys.rs, bitsinstall's access.rs)
//   standin/server.key.pem, standin/server.crt.pem  the same server key and certificate as PEM, for host-side
//                                                stand-ins of bitsmcp (Python's ssl loads PEM only; minipc/selftest.py)
//   ungranted/{client.key,client.crt,pins/}      a second store (W65-1, Georg 03.12.): its key is paired
//   stick/paired/second.der                      (paired/second.der) but neither confirmed nor granted, for the
//                                                scenarios that prove what a client without full access may not do
// Both certificates come from mcp-keys.mjs's makeClient (the layout bitsmcp's cert.rs writes too). <dir> must not
// exist yet: xtask makes it beside the store and renames it into place.
import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { fingerprint, makeClient, pem } from '../../mcp/mcp-keys.mjs';

const dir = process.argv[2];
if (!dir || process.argv.length !== 3) {
  console.error('usage: node host/tests/lib/mcp-test-keys.mjs <new dir>');
  process.exit(2);
}
mkdirSync(dir, { mode: 0o700 });
for (const d of ['pins', 'stick', 'stick/paired', 'standin', 'ungranted', 'ungranted/pins']) mkdirSync(join(dir, d), { mode: 0o700 });
const client = makeClient('bitsos-test qemu');
const server = makeClient('bitsmcp');
// A PKCS#8 PEM's body is the DER bitsmcp reads (ring's EcdsaKeyPair::from_pkcs8).
const serverKey = Buffer.from(server.keyPem.replace(/-----[^-]+-----/g, '').replace(/\s+/g, ''), 'base64');
writeFileSync(join(dir, 'client.key'), client.keyPem, { mode: 0o600 });
writeFileSync(join(dir, 'client.crt'), pem(client.der), { mode: 0o644 });
writeFileSync(join(dir, 'pins', '127.0.0.1.der'), server.der, { mode: 0o644 });
writeFileSync(join(dir, 'stick', 'server.key'), serverKey, { mode: 0o600 });
writeFileSync(join(dir, 'stick', 'server.crt'), server.der, { mode: 0o644 });
writeFileSync(join(dir, 'stick', 'paired', 'first.der'), client.der, { mode: 0o644 });
writeFileSync(join(dir, 'stick', 'confirmed'), `${fingerprint(client.der)}\n`, { mode: 0o644 });
writeFileSync(join(dir, 'standin', 'server.key.pem'), server.keyPem, { mode: 0o600 });
writeFileSync(join(dir, 'standin', 'server.crt.pem'), pem(server.der), { mode: 0o644 });
// Not in `confirmed` (only a confirmed key may ask for full access) and in no grant: paired, nothing more.
const second = makeClient('bitsos-test qemu ungranted');
writeFileSync(join(dir, 'ungranted', 'client.key'), second.keyPem, { mode: 0o600 });
writeFileSync(join(dir, 'ungranted', 'client.crt'), pem(second.der), { mode: 0o644 });
writeFileSync(join(dir, 'ungranted', 'pins', '127.0.0.1.der'), server.der, { mode: 0o644 });
writeFileSync(join(dir, 'stick', 'paired', 'second.der'), second.der, { mode: 0o644 });
console.log(`test keys: client sha256 ${fingerprint(client.der)}, ungranted ${fingerprint(second.der)}, server sha256 ${fingerprint(server.der)} (${dir})`);
