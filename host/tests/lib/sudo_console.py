"""STB (wave 64): the text console after sudo came. It starts as Georg's user (prompt `/ $ `), not as root; at the
first start of an image (no sudo password on its stick yet) init first asks for a new password twice
(`passwd --first`); Alt+Up switches to `sudo -s` (the password, then root's shell `/ # ` in /). The one helper
every console scenario uses to get where it was before wave 64 (root's `/ # `), with the real path: the first-start
answer and sudo, never a back door.

The caller gives three things it already has: `screen()` (the console's text now), `type_line(s)` (types s and
Enter, injected or real keys) and `alt_up()` (presses Alt+Up). The scenarios' password is `PASSWORD`."""
import re
import time

PASSWORD = "bitsos-pruefung"
FIRST = ("Geben Sie ein neues Passwort ein", "New password")
RETYPE = ("Geben Sie das neue Passwort erneut ein", "Retype new password")
SUDO = ("[sudo] Passwort für user", "[sudo] password for user")
USER_PROMPT = "/ $"
ROOT_PROMPT = "/ #"


ALL = FIRST + RETYPE + SUDO + (USER_PROMPT, ROOT_PROMPT)


def state(text):
    """Where the console stands: the lowest line that starts with one of `ALL`. Lines of programs and of the kernel
    log can come below a prompt that waits (init's notes, warnings); they say nothing about it and are passed."""
    for line in reversed(text.splitlines()):
        line = line.strip()
        for w in ALL:
            if line.startswith(w):
                return w
    return ""


def wait_last(screen, wants, what, timeout):
    """Waits until the console stands at one of `wants`; returns the one seen."""
    end = time.time() + timeout
    seen, text = "", ""
    while time.time() < end:
        text = screen()
        seen = state(text)
        if seen in wants:
            return seen
        time.sleep(0.3)
    raise SystemExit(f"RED: {what}: the console stands at {seen!r}, not at one of {wants!r}\n--- the console's last rows ---\n{text[-1500:]}")


def first_start(screen, type_line, timeout=120):
    """Answers init's first-start question if it is asked; returns once the user's shell waits."""
    got = wait_last(screen, FIRST + (USER_PROMPT, ROOT_PROMPT), "the console after the boot", timeout)
    # A refusal (passwd says why, e.g. the stick could not take it yet) asks anew, as a person would type again.
    for _ in range(3):
        if got not in FIRST:
            break
        type_line(PASSWORD)
        wait_last(screen, RETYPE, "the first start asks for the password again", 20)
        type_line(PASSWORD)
        got = wait_last(screen, FIRST + (USER_PROMPT, ROOT_PROMPT), "the user's shell after the first start", 30)
    if got in FIRST:
        raise SystemExit("RED: the first start did not take the sudo password three times")
    print("ok: the first start took the sudo password")
    return got


def to_root(screen, type_line, alt_up, timeout=120):
    """From a boot to root's console shell (`/ # `): the first start if asked, then Alt+Up and sudo's password."""
    if first_start(screen, type_line, timeout) == ROOT_PROMPT:
        return
    alt_up()
    wait_last(screen, SUDO, "sudo asks after Alt+Up", 20)
    type_line(PASSWORD)
    wait_last(screen, (ROOT_PROMPT,), "root's shell after sudo", 30)
    print("ok: root's console shell through sudo")


def count(text, needles):
    return sum(text.count(n) for n in needles)


def wait_new(screen, needles, before, what, timeout=30):
    """Waits until one of `needles` shows more often than `before` times; returns the console's text."""
    end = time.time() + timeout
    t = ""
    while time.time() < end:
        t = screen()
        if count(t, needles) > before:
            return t
        time.sleep(0.3)
    raise SystemExit(f"RED: {what}: none of {needles!r} came\n{t[-2000:]}")


def answer(screen, type_line, cmd, tag, timeout=30):
    """Types `cmd; echo <tag>=$?` (a fresh screen first) and returns the exit code the line shows."""
    type_line("clear")
    time.sleep(0.5)
    type_line(f"{cmd}; echo {tag}=$?")
    end = time.time() + timeout
    t = ""
    while time.time() < end:
        t = screen()
        for line in t.splitlines():
            if line.strip().startswith(f"{tag}="):
                return line.strip()[len(tag) + 1:]
        time.sleep(0.3)
    raise SystemExit(f"RED: {cmd!r}: no {tag}= line\n{t[-2000:]}")


CURRENT = ("Geben Sie das aktuelle Passwort ein", "Current password")
UNCHANGED = ("passwd: Passwort nicht geändert", "passwd: password unchanged")
UPDATED = ("passwd: Passwort erfolgreich geändert", "passwd: password updated successfully")
TOKEN_ERROR = ("Fehler beim Ändern des Authentifizierungstoken", "Authentication token manipulation error")
REQUIRED = ("Ein Passwort ist notwendig", "a password is required")


def passwd(screen, type_line, current, new, what):
    """`passwd` in the user's shell: the current password, then `new` twice (None: the current one is wrong and
    nothing more is asked). Returns the console's text after passwd's last line."""
    type_line("clear")
    time.sleep(0.5)
    t = screen()
    ended = count(t, UNCHANGED + UPDATED)
    type_line("passwd")
    wait_new(screen, CURRENT, count(t, CURRENT), f"{what}: passwd asks for the current password")
    type_line(current)
    if new is not None:
        t = wait_new(screen, FIRST, count(screen(), FIRST), f"{what}: passwd asks for the new one")
        type_line(new)
        wait_new(screen, RETYPE, count(t, RETYPE), f"{what}: passwd asks for it again")
        type_line(new)
    t = wait_new(screen, UNCHANGED + UPDATED, ended, f"{what}: passwd's last line", 30)
    wait_last(screen, (USER_PROMPT,), f"{what}: the user's prompt after passwd", 20)
    return t


def user_checks(screen, type_line, alt_up):
    """From the user's console shell (uid 1000): the time stamp per terminal session and passwd with the real rights.
    Ends in a new user shell, the password unchanged (`PASSWORD`)."""
    wait_last(screen, (USER_PROMPT,), "the user's shell", 60)
    # sudo -v asks once; within the 5 minutes the same session asks no more (sudo -n).
    type_line("clear")
    time.sleep(0.5)
    type_line("sudo -v")
    wait_last(screen, SUDO, "sudo -v asks for the password", 20)
    type_line(PASSWORD)
    wait_last(screen, (USER_PROMPT,), "the user's prompt after sudo -v", 30)
    rc = answer(screen, type_line, "sudo -n true", "ts1")
    if rc != "0":
        raise SystemExit(f"RED: the same session asked again within 5 minutes (sudo -n gave {rc})")
    print("ok: the time stamp holds for the session that gave the password")
    # Alt+Up: root's shell is a new session, so sudo asks again; back with Alt+Up: a new user shell asks too.
    alt_up()
    wait_last(screen, SUDO, "a new session (Alt+Up) asks for the password although the old one has a time stamp", 20)
    type_line(PASSWORD)
    wait_last(screen, (ROOT_PROMPT,), "root's shell after Alt+Up", 30)
    alt_up()
    wait_last(screen, (USER_PROMPT,), "the user's shell again after Alt+Up", 30)
    rc = answer(screen, type_line, "sudo -n true", "ts2")
    if rc != "1" or not any(r in screen() for r in REQUIRED):
        raise SystemExit(f"RED: a new user shell took the old session's time stamp (sudo -n gave {rc})")
    print("ok: a new session on the same terminal asks again")
    # passwd as uid 1000: a wrong current password changes nothing, the right one changes it.
    t = passwd(screen, type_line, "falsch-" + PASSWORD, None, "a wrong current password")
    if not any(x in t for x in TOKEN_ERROR) or not any(x in t for x in UNCHANGED):
        raise SystemExit(f"RED: passwd took a wrong current password\n{t[-2000:]}")
    if answer(screen, type_line, f"echo {PASSWORD} | sudo -k -S -p '' true", "pw1") != "0":
        raise SystemExit("RED: the old password no longer works after a refused passwd")
    new = PASSWORD + "-neu"
    t = passwd(screen, type_line, PASSWORD, new, "the right current password")
    if not any(x in t for x in UPDATED):
        raise SystemExit(f"RED: passwd did not change the password\n{t[-2000:]}")
    if answer(screen, type_line, f"echo {new} | sudo -k -S -p '' true", "pw2") != "0":
        raise SystemExit("RED: sudo does not take the new password")
    t = passwd(screen, type_line, new, PASSWORD, "back to the scenario's password")
    if not any(x in t for x in UPDATED) or answer(screen, type_line, f"echo {PASSWORD} | sudo -k -S -p '' true", "pw3") != "0":
        raise SystemExit(f"RED: the password could not be set back\n{t[-2000:]}")
    type_line("clear")
    print("ok: passwd asks the current password as uid 1000 and changes it only with the right one")


def to_root_mcp(call):
    """`to_root` over MCP: `call(name, args)` answers the tool's text (screen, send_keys)."""
    to_root(lambda: call("screen", {"format": "text"}), lambda t: call("send_keys", {"text": t + "\n"}), lambda: call("send_keys", {"keys": ["alt+up"]}))


def to_root_qmp(serial, qmp_keys, type_text):
    """`to_root` where no MCP answers (mcp=service): the console as the serial log mirrors it (`serial()`), QEMU's
    keyboard (`qmp_keys(names)` presses the qcodes together, `type_text(s)` types s)."""
    to_root(serial, lambda t: type_text(t + "\n"), lambda: qmp_keys(["alt", "up"]))


def qmp_type_module():
    """mcp/qmp_type.py (QEMU's keyboard on V2's German layout), found beside this folder also under python3 -I."""
    import os
    import sys
    mcp = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "mcp")
    if mcp not in sys.path:
        sys.path.insert(0, mcp)
    import qmp_type  # noqa: E402
    return qmp_type


def serial_of(log):
    """The console as the serial log at `log` mirrors it."""
    def serial():
        with open(log, "rb") as f:
            return f.read().decode("utf-8", "replace")
    return serial


def wait_console(log, timeout=120):
    """Until init started the console shell (or asks the first start's question there)."""
    end = time.time() + timeout
    while not re.search(r"init: (started the console shell|first start: asking)", serial_of(log)()):
        if time.time() > end:
            raise SystemExit("RED: the console shell did not start")
        time.sleep(1)


def to_root_at(cmd, log):
    """`to_root_qmp` for a scenario with QEMU's QMP command function `cmd` (`qmp_type.connect`) and its serial log
    at `log`: waits for the console shell first."""
    qt = qmp_type_module()
    wait_console(log)
    to_root_qmp(serial_of(log), lambda names: qt.press(cmd, names), lambda t: qt.type_text(cmd, t))


def main(argv):
    """For shell scenarios: `sudo_console.py <qmp socket> <serial log> user|root` answers the first start over QEMU's
    keyboard (and with `root` makes the console root's); the console is read from the serial log."""
    qt = qmp_type_module()
    qmp, log, who = argv[1], argv[2], argv[3]
    cmd = qt.connect(qmp)
    if who == "root":
        to_root_at(cmd, log)
    else:
        first_start(serial_of(log), lambda t: qt.type_text(cmd, t + "\n"))


if __name__ == "__main__":
    main(__import__("sys").argv)
