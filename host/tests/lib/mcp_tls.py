#!/usr/bin/env python3
"""The one way the Python helpers reach BitsOS's MCP (wave 65: bitsmcp over mutual TLS, nothing else): this host's
key from a key store (client.key, client.crt), the machine's certificate pinned (pins/<host>.der); a connection that
shows another key is refused before anything is sent. Plain HTTP carries only the pairing (host/mcp/pair.mjs).

QEMU scenarios: `Qemu(host, port, timeout=N)` is a drop-in for http.client.HTTPConnection with the build tree's
test store (`test_store()`: BITSOS_MCP_STORE as host/tests/lib/mcp.bash exports it, else target/xtask/mcp-test,
which `cargo xtask image --test-pairing` makes and pairs into the image). Each of its connections after a start (or
anew after a Reload, a reset or a power cut) waits while bitsmcp says the full-access grants are not loaded yet
(as mcp-call.mjs's waitGrants), so a scenario's first tool sees the grant the image carries. `Qemu(..., store=
ungranted_store())` is the second test key, paired without a grant (W65-1).
The Mini-PC: store_of(tls, token_file), call(hostport, token, name, args, timeout, tls, token_file), call_full.
As a command (a quick look; the self-check in host/tests/mcp/05-desk-tools.sh):
  mcp_tls.py <host:port> <tool> [json] --tls DIR|auto [--token-file F]   (token: BITSOS_TOKEN or the file)
Exit 0 answer, 1 the tool's error, 2 not asked (pin, store, unreachable)."""
import base64
import http.client
import json
import os
import re
import ssl
import sys
import time

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", ".."))
# The first words of access_status while the installer has not handed the kernel its grants (mcp-wire NOT_LOADED).
NOT_LOADED = "grants not loaded yet"


def _grant_wait_s():
    v = os.environ.get("BITSOS_GRANT_WAIT_MS", "")
    return int(v) / 1000 if v.isdigit() else 45.0


class PinError(Exception):
    pass


def store_of(tls, token_file=None):
    """--tls's value: a directory, or auto (BITSOS_MCP_STORE, else bitsos-mcp/ next to the token file, else
    ~/.config/bitsos-mcp), as host/mcp/mcp-keys.mjs defaultStore."""
    if tls not in ("auto", True):
        return tls
    if os.environ.get("BITSOS_MCP_STORE"):
        return os.environ["BITSOS_MCP_STORE"]
    if token_file:
        return os.path.join(os.path.dirname(os.path.abspath(token_file)), "bitsos-mcp")
    return os.path.join(os.path.expanduser("~"), ".config", "bitsos-mcp")


def test_store():
    """The QEMU scenarios' store: BITSOS_MCP_STORE (host/tests/lib/mcp.bash), else this tree's target/xtask/mcp-test."""
    return os.environ.get("BITSOS_MCP_STORE") or os.path.join(ROOT, "target", "xtask", "mcp-test")


def ungranted_store():
    """The second test key (W65-1): paired into every --test-pairing image, never confirmed, never granted; the
    scenarios that prove what a client without full access may not do (BITSOS_MCP_STORE_UNGRANTED, mcp.bash)."""
    return os.environ.get("BITSOS_MCP_STORE_UNGRANTED") or os.path.join(ROOT, "target", "xtask", "mcp-test", "ungranted")


def pin_file(store, host):
    name = re.sub(r"[^A-Za-z0-9.-]", "_", re.sub(r":\d+$", "", host))
    return os.path.join(store, "pins", f"{name}.der")


class Pinned(http.client.HTTPSConnection):
    """HTTPS with this host's client key; the server's certificate must be exactly the pinned one."""

    def __init__(self, host, port, store, timeout):
        crt, key = os.path.join(store, "client.crt"), os.path.join(store, "client.key")
        pf = pin_file(store, host)
        for f, what in ((crt, "client key"), (pf, f"pinned key for {host}")):
            if not os.path.exists(f):
                raise PinError(f"no {what} in {store}: pair first (node host/mcp/pair.mjs {host}:<port> --store {store})")
        with open(pf, "rb") as f:
            self.pin = f.read()
        self.pin_path = pf
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        ctx.minimum_version = ssl.TLSVersion.TLSv1_3
        # The pin is the check (self-signed keys, as mcp-call.mjs): no CA, no host name.
        ctx.check_hostname = False
        ctx.verify_mode = ssl.CERT_NONE
        ctx.load_cert_chain(crt, key)
        super().__init__(host, port, timeout=timeout, context=ctx)

    def connect(self):
        super().connect()
        got = self.sock.getpeercert(binary_form=True)
        if got != self.pin:
            self.sock.close()
            raise PinError(f"REFUSED: the MCP service at {self.host}:{self.port} shows ANOTHER KEY than the paired one ({self.pin_path}); nothing was sent")


def _status(host, port, store, auth, timeout):
    """access_status's text over a connection of its own."""
    c = Pinned(host, port, store, timeout)
    try:
        body = {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "access_status", "arguments": {}}}
        c.request("POST", "/mcp", json.dumps(body), {"Authorization": auth, "Content-Type": "application/json", "Accept": "application/json"})
        r = c.getresponse()
        data = r.read()
        if r.status != 200:
            return f"HTTP {r.status}"
        j = json.loads(data)
        return "".join(i.get("text", "") for i in j.get("result", {}).get("content", []) if i.get("type") == "text")
    finally:
        c.close()


class Qemu(Pinned):
    """http.client.HTTPConnection's shape for the QEMU scenarios (see the module text): the test store, and the
    wait for the grants. Every connection asks access_status first, over a connection of its own: a scenario
    restarts its machine (system_reset, a Reload, a power cut) without this process seeing the service go, so no
    earlier answer tells whether this start's installer has handed over the grants yet. `granted`: False for a
    store the image pairs without a grant (UNGRANTED_STORE), which then hears no note about the missing grant."""

    def __init__(self, host, port, timeout=None, store=None, granted=None):
        self.store = store or test_store()
        self.granted = granted if granted is not None else self.store != ungranted_store()
        self.auth = None
        super().__init__(host, port, self.store, timeout)

    def putheader(self, header, *values):
        if header.lower() == "authorization" and values:
            self.auth = values[0] if isinstance(values[0], str) else values[0].decode()
        super().putheader(header, *values)

    def connect(self):
        # Before this connection's own handshake: bitsmcp closes a connection that sends nothing for a second.
        if self.auth:
            self.wait_grants()
        super().connect()

    def wait_grants(self):
        """Returns once the grants are loaded (or after the wait); OSError when the service does not answer at all,
        as the connection itself would."""
        end, said = time.monotonic() + _grant_wait_s(), False
        while True:
            try:
                text = _status(self.host, self.port, self.store, self.auth, 30)
            except (http.client.HTTPException, ValueError) as e:
                text = f"{NOT_LOADED} ({e})"
            if text == "HTTP 401":
                # A request with a wrong token (a scenario's own refusal check): nothing learnt about the grants.
                return
            if not text.startswith(NOT_LOADED) or time.monotonic() >= end:
                if text.startswith(NOT_LOADED):
                    print(f"note: after {_grant_wait_s():.0f} s bitsmcp still says \"{text}\"; going on", file=sys.stderr, flush=True)
                elif self.granted and not text.startswith("full access"):
                    print(f"note: the test image's grant does not hold: bitsmcp says \"{text}\"", file=sys.stderr, flush=True)
                return
            if not said:
                print(f"waiting: bitsmcp says \"{NOT_LOADED}\" (the installer reads them once /data is up) ...", file=sys.stderr, flush=True)
                said = True
            time.sleep(1)


def call(hostport, token, name, args=None, timeout=330, tls="auto", token_file=None):
    """One tools/call -> (isError, text). tls: a key store or auto."""
    err, text, _ = call_full(hostport, token, name, args, timeout, tls, token_file)
    return err, text


def call_full(hostport, token, name, args=None, timeout=330, tls="auto", token_file=None):
    """`call`, with the answer's images: (isError, text, [png bytes])."""
    if not tls:
        raise PinError("no key store: BitsOS's MCP speaks TLS only (--tls DIR|auto)")
    host, port = hostport.rsplit(":", 1)
    c = Pinned(host, int(port), store_of(tls, token_file), timeout)
    try:
        body = {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args or {}}}
        c.request("POST", "/mcp", json.dumps(body), {"Authorization": f"Bearer {token}", "Content-Type": "application/json", "Accept": "application/json, text/event-stream"})
        r = c.getresponse()
        data = r.read()
        if r.status != 200:
            raise ValueError(f"HTTP {r.status}")
        j = json.loads(data)
        if "result" not in j:
            raise ValueError(f"{j}")
        text = "\n".join(i.get("text", "") for i in j["result"]["content"] if i["type"] == "text")
        images = [base64.b64decode(i["data"]) for i in j["result"]["content"] if i["type"] == "image"]
        return j["result"].get("isError", False), text, images
    finally:
        c.close()


def main(argv):
    opts, rest = {}, []
    it = iter(argv)
    for a in it:
        if a in ("--tls", "--token-file"):
            opts[a[2:]] = next(it, None)
        else:
            rest.append(a)
    if len(rest) not in (2, 3) or None in opts.values() or "tls" not in opts:
        print(__doc__.split("As a command")[1], file=sys.stderr)
        return 2
    token = os.environ.get("BITSOS_TOKEN")
    if opts.get("token-file"):
        with open(opts["token-file"]) as f:
            token = f.read().strip()
    if not token:
        print("no token: BITSOS_TOKEN or --token-file", file=sys.stderr)
        return 2
    args = json.loads(rest[2]) if len(rest) == 3 else {}
    try:
        err, text = call(rest[0], token, rest[1], args, 60, opts["tls"], opts.get("token-file"))
    except (PinError, OSError, ValueError, http.client.HTTPException) as e:
        print(e, file=sys.stderr)
        return 2
    print(text)
    return 1 if err else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
