#!/bin/sh
# Run from the workspace root. Each trial gets a fresh link and TCP state.
set -eu
example=${1:-target/release/examples/ip_echo}
test -x "$example" || { echo "Build the ip_echo example first." >&2; exit 1; }

trial() {
    if [ "$(id -u)" = 0 ]; then
        unshare -n python3 -I -B validation/delayed-echo.py "$example" "$@"
    else
        unshare -Urn python3 -I -B validation/delayed-echo.py "$example" "$@"
    fi
}

# Alternate which policy runs first within each pair.
for repetition in 1 2 3 4 5; do
    case "$repetition" in
        2|4) order="bbr cubic" ;;
        *) order="cubic bbr" ;;
    esac
    for rate in 12 48; do
        for rtt in 20 80; do
            if [ "$rate" = 48 ] && [ "$rtt" = 20 ]; then
                continue
            fi
            modes="none both"
            if [ "$rate" = 48 ]; then
                modes="$modes to-linux to-rust"
            fi
            for mode in $modes; do
                for policy in $order; do
                    trial "$policy" --rate "$rate" --rtt "$rtt" --faults "$mode"
                done
            done
        done
    done
done
