#!/usr/bin/env bash
# Run at the repository root with an AppArmor-enabled Linux image and
# absolute paths to Nix-built static BusyBox, apparmor_parser and QEMU.
set -euo pipefail
: "${KERNEL:?}" "${BUSYBOX:?}" "${PARSER:?}" "${QEMU:?}"
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
root="$work/root"
mkdir "$root"
python3 next/install/subscription-policy.py matrix-browser > "$root/profile"
mkdir -p "$root"/{bin,sys,proc,dev,tmp,etc/apparmor}
cd "$root"
cp -L "$BUSYBOX" bin/busybox
cp -L "$PARSER" bin/apparmor_parser
while read -r dep; do
    mkdir -p ".$(dirname "$dep")"
    cp -L "$dep" ".$dep"
done < <(ldd "$PARSER" | grep -oE '/nix/store/[^ ]+' | sort -u)
ln -s busybox bin/sh
cat >init <<'GUEST'
#!/bin/sh
export PATH=/bin
busybox mount -t devtmpfs devtmpfs /dev
exec >/dev/console 2>&1
busybox mount -t proc proc /proc
busybox mount -t sysfs sysfs /sys
busybox mount -t securityfs securityfs /sys/kernel/security
check() {
  apparmor_parser -K -a /profile || return 1
  state=/home/matrix-browser/.local/state/cowboy-machine/services/svc-fixture
  program=$state/plugins/claude-code/generations/one/content/runtime/provider_cli-claude/content/package
  acct=$state/provider-auth/accounts/first
  busybox mkdir -p "$program" "$acct/browser" /home/ubuntu
  busybox cp /bin/busybox "$program/claude"
  read_file() ( exec -a cat "$program/claude" "$1" )
  echo synthetic >/home/ubuntu/old
  echo synthetic >"$acct/browser/snapshot"
  echo allowed >"$acct/normal"
  busybox cat /home/ubuntu/old "$acct/browser/snapshot" || return 1
  read_file /proc/self/attr/current | busybox grep 'matrix-next-claude-cli (enforce)' || return 1
  read_file "$acct/normal" || return 1
  if read_file /home/ubuntu/old; then return 1; fi
  if read_file "$acct/browser/snapshot"; then return 1; fi
  echo BOUNDARIES-PASS
}
check || echo BOUNDARIES-FAIL
busybox dmesg | busybox grep -i denied
busybox poweroff -f
GUEST
chmod +x init
chmod -R a+rX nix bin
find . -print0 | cpio --owner=0:0 --null -o -H newc > "$root.cpio"
timeout 30 "$QEMU" -accel kvm -cpu host -m 512 -nodefaults -display none \
    -serial stdio -no-reboot -nic none -kernel "$KERNEL" -initrd "$root.cpio" \
    -append 'console=ttyS0 apparmor=1 security=apparmor lsm=capability,apparmor panic=-1 quiet' \
    | tee "$work/log"
grep -q '^BOUNDARIES-PASS' "$work/log"
