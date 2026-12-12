"""Who changes which settings at all, as the reference states it (plan/DECISIONS.md, 01.12.2026): the AI's
settings only the desktop's page „KI“ (RV-4), the system settings only root ("root with sudo": the kernel's
switches, CONFIG.TXT and /sys/bitsos, and the logs' settings), the rules for programs only Georg's own input on
the desktop or root (PM-3, "Wave 64"). The scenarios expect these, not what settingsd's rules.rs says:
`check_rules_rs` turns RED when rules.rs draws them otherwise."""
import re

RULES_RS = "user/services/settingsd/src/rules.rs"

# RV-4: the AI's namespace.
DESK = "ai"
# "root with sudo": the kernel's switches and the logs' settings (access log, data journal, history length; the
# kernel's log level is kernel.loglevel).
SYSTEM = ["kernel", "settings.history_keep", "access", "journal"]
# PM-3: the rules for programs (permd's keys).
PERM = "perm"


def under(key, prefix):
    """registry.rs `under`: the key itself or a key below it."""
    return key == prefix or key.startswith(prefix + ".")


def rule(key, applier_by=None):
    """The refusal a program of uid 1000 gets for a change of `key`: "not_desktop", "needs_root", "desk_or_root"
    or None. A key whose applier is the kernel writes CONFIG.TXT and /sys/bitsos, root's files, wherever its name
    stands."""
    if under(key, DESK):
        return "not_desktop"
    if any(under(key, p) for p in SYSTEM) or applier_by == "kernel":
        return "needs_root"
    if under(key, PERM):
        return "desk_or_root"
    return None


def check_rules_rs():
    """RED (SystemExit) when rules.rs's namespaces differ from the reference above."""
    src = open(RULES_RS, encoding="utf-8").read()
    desk = re.search(r'pub fn desk_only\(key: &str\) -> bool \{\s*under\(key, "([a-z]+)"\)', src)
    system = re.search(r'const SYSTEM: \[&str; \d+\] = \[([^\]]*)\];', src)
    perm = re.search(r'const PERM: &str = "([a-z]+)";', src)
    if desk is None or system is None or perm is None:
        raise SystemExit(f"RED: {RULES_RS}: desk_only, SYSTEM or PERM not found")
    got = (desk.group(1), re.findall(r'"([a-z_.]+)"', system.group(1)), perm.group(1))
    if got != (DESK, SYSTEM, PERM):
        raise SystemExit(f"RED: {RULES_RS} draws the rules as {got}, the reference as {(DESK, SYSTEM, PERM)}")
