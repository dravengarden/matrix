#!/usr/bin/env bash
# Run from the repo root. Keep even a missing subprocess mock off the network.
set -eu
scratch=$(mktemp -d)
trap 'unlink "$scratch/ssh"; rmdir "$scratch"' EXIT
printf '%s\n' '#!/bin/sh' 'echo "SSH blocked in release tests" >&2' 'exit 127' > "$scratch/ssh"
chmod 700 "$scratch/ssh"
export PATH="$scratch:$PATH"
test "$(command -v ssh)" = "$scratch/ssh"
python3 -B -m unittest discover -s next/install -p 'test_machine_switch.py'
python3 -B -m unittest discover -s next/install -p 'test_worker_pair.py'
cd next/release
python3 -B -m unittest test_guard_repair test_worker_guard test_page test_faults test_owner test_return test_rolling test_places test_timers test_rehearse
