# Georg 27.11.2026: the RX 9070 XT (1002:7550) stays untouched from CachyOS. A dr test's host half (a program that
# opens the host's render nodes or enumerates them through libdrm) never runs on a host that has it; its render node
# is found through sysfs alone (the PCI ids the kernel shows), never opened.

# Prints the RX 9070 XT's render node of this host (renderD129), or nothing.
host_9070xt() {
    local n
    for n in /sys/class/drm/renderD*; do
        [ -e "$n/device/vendor" ] && [ -e "$n/device/device" ] || continue
        if [ "$(cat "$n/device/vendor")" = 0x1002 ] && [ "$(cat "$n/device/device")" = 0x7550 ]; then
            echo "${n##*/}"
            return
        fi
    done
}

# The plain red of a host that has the card (plan/KNOWN-REDS.md, class environment).
red_9070xt() {
    echo "RED: this host's /dev/dri/$1 is the RX 9070 XT (1002:7550), which no test opens from CachyOS (Georg 27.11.2026): the host reference cannot run here"
}
