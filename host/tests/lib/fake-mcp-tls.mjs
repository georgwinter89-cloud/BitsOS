// fake-mcp-tls.mjs (wave 65, MA): what a host-only test needs to put a stand-in of bitsmcp in front of host/mcp's
// tools, which speak TLS only: a key store with a client key and the stand-in's certificate pinned for 127.0.0.1,
// the stand-in's https options, and the environment for the tool under test (the store as --tls auto finds it; no
// wait for the grants, which a stand-in does not keep).
import { resolve } from 'node:path';
import { clientKey, makeClient, pem, writePin } from '../../mcp/mcp-keys.mjs';

export function fakeTls(dir) {
  const store = resolve(dir, 'store');
  clientKey(store, { make: true });
  const server = makeClient('bitsmcp stand-in');
  writePin(store, '127.0.0.1', server.der);
  return {
    store,
    options: { key: server.keyPem, cert: pem(server.der), minVersion: 'TLSv1.3' },
    env: { BITSOS_MCP_STORE: store, BITSOS_GRANT_WAIT_MS: '0' },
  };
}
