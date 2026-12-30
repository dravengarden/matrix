#!/usr/bin/env bash
# Run the offline guest once on this host, as root, and leave nothing behind.
#   host.sh BUNDLE RUNTIME SCRATCH RESULT [with-record]
# BUNDLE is the unpacked guest, RUNTIME the `content/runtime` folder of the
# installed package (or a folder of fakes), SCRATCH a new directory for this
# run alone, RESULT an existing directory for the logs.
set -euo pipefail
[ "$(id -u)" = 0 ] && [ $# -ge 4 ] || { echo "usage: as root: host.sh BUNDLE RUNTIME SCRATCH RESULT [with-record]" >&2; exit 2; }
bundle=$(realpath "$1") runtime=$(realpath "$2") scratch=$3 result=$(realpath "$4") record=${5-}
umask 077
name=official-count
free() { awk '/^MemAvailable/ {print int($2/1024)}' /proc/meminfo; }
stall() { awk '/^some/ {split($2,a,"="); print int(a[2])}' /proc/pressure/memory; }
say() { echo "$(date -u +%T) $*" | tee -a "$result/host.log"; }
stop() { say "STOP $*"; exit 1; }

(cd "$bundle" && sha256sum --quiet -c SHA256SUMS) || stop "the bundle was changed"
[ -c /dev/kvm ] || stop "no hardware virtualisation"
[ "$(free)" -ge 5000 ] || stop "only $(free) MiB are free"
systemctl is-active --quiet "$name" && stop "another run is active"
mkdir -m 755 "$scratch"
scratch=$(realpath "$scratch")
cleanup() {
  systemctl stop "$name.service" "$name-pack.service" 2>/dev/null || true
  rm -rf --one-file-system -- "$scratch"
  chown -R "${SUDO_UID:-0}:${SUDO_GID:-0}" "$result"
  say "removed the scratch directory, $(free) MiB free"
}
trap cleanup EXIT

# The same limits for every process of this run. No network at all, no home
# directory, no other device, the first one to go when memory runs short.
limits=(--collect --quiet -p PrivateNetwork=yes -p IPAddressDeny=any -p MemorySwapMax=0 -p CPUWeight=idle
  -p IOWeight=1 -p Nice=19 -p OOMScoreAdjust=1000 -p NoNewPrivileges=yes -p ProtectSystem=strict -p PrivateTmp=yes
  -p ProtectKernelTunables=yes -p ProtectKernelModules=yes -p ProtectControlGroups=yes -p LimitCORE=0)

# The packer sees the program folders and nothing else of that home. The
# package is private to its owner there. In the guest another user runs it.
mkdir "$scratch/disk"
systemd-run --wait --unit "$name-pack" "${limits[@]}" -p MemoryMax=768M -p CPUQuota=100% -p RuntimeMaxSec=600 \
  -p ProtectHome=tmpfs -p "BindReadOnlyPaths=$runtime:/run/package/runtime" -p "ReadWritePaths=$scratch/disk" \
  -p "RestrictAddressFamilies=AF_UNIX" -p "BindReadOnlyPaths=-/nix/store" \
  "$(command -v mksquashfs)" /run/package "$scratch/disk/app" -all-root -noD -noI -noF -noX -no-xattrs -processors 1 \
  -mem 256M -no-progress -quiet -action "chmod(go+rX)@true" \
  -p "variant f 444 0 0 echo ${VARIANT:-none}" ${record:+-p "with-record f 444 0 0 echo yes"}
[ -s "$scratch/disk/app" ] || stop "the program disk was not made"
# Only the programs may be on it.
unsquashfs -l -d '' "$scratch/disk/app" > "$result/disk.list"
if grep -E '/(\.credentials\.json|\.claude\.json|profile\.json|identity\.json|\.ssh|provider-auth|native)(/|$)' "$result/disk.list"; then
  stop "a file of a sign-in is on the program disk"
fi
if grep -vE '^(/runtime(/(metadata\.json|(provider_cli-claude|provider_adapter-claude|acp_runtime-node)(/.*)?))?|/variant|/with-record|)$' \
  "$result/disk.list"; then stop "something else is on the program disk"; fi
chmod 444 "$scratch/disk/app"; chmod 755 "$scratch/disk"
say "program disk $(sha256sum < "$scratch/disk/app" | cut -c1-16), $(free) MiB free"

touch "$result/guest.log"
monitor=$(cat "$bundle/monitor")
network=()
person=(-p DynamicUser=yes -p SupplementaryGroups=kvm -p RestrictAddressFamilies=AF_UNIX)
# The control of the rehearsal: a guest with a card must refuse to start anything.
if [ "${CONTROL-}" = card ]; then
  network=(--net "tap=,mac=52:54:00:00:00:01")
  person=(-p "DeviceAllow=/dev/net/tun rw")
fi
systemd-run --unit "$name" "${limits[@]}" -p MemoryMax=2500M -p CPUQuota=150% -p TasksMax=64 -p RuntimeMaxSec=3h \
  -p ProtectHome=yes -p DevicePolicy=closed -p "DeviceAllow=/dev/kvm rw" -p "BindReadOnlyPaths=$bundle/store:/nix/store" \
  "${person[@]}" \
  -p "BindReadOnlyPaths=$bundle/kernel:/run/guest/kernel" -p "BindReadOnlyPaths=$bundle/initrd:/run/guest/initrd" \
  -p "BindReadOnlyPaths=$scratch/disk/app:/run/guest/app" -p "StandardOutput=append:$result/guest.log" \
  -p "StandardError=append:$result/monitor.log" -p StandardInput=null \
  "$monitor" --kernel /run/guest/kernel --initramfs /run/guest/initrd --cmdline "console=ttyS0 quiet loglevel=1 panic=5 quiet_s=${QUIET:-20}" \
  --cpus boot=2 --memory size=2048M --disk path=/run/guest/app,readonly=on,image_type=raw --rng src=/dev/urandom \
  --serial tty --console off "${network[@]}"
# From outside: which network the monitor itself can see. A list with anything
# but the loopback device ends the run.
for _ in $(seq 50); do
  pid=$(systemctl show -P MainPID "$name")
  [ "$pid" = 0 ] || [ "$(readlink "/proc/$pid/exe" | sed 's|.*/||')" != cloud-hypervisor ] || break
  sleep .1
done
seen=$(tail -n +3 "/proc/$pid/net/dev" | cut -d: -f1 | tr -d ' ' | paste -sd, -) || seen=unknown
say "network of the monitor: $seen"
if [ "$seen" != lo ] && [ "${CONTROL-}" != card ]; then systemctl kill -s KILL "$name"; stop "the monitor sees a network"; fi
ls -l "/proc/$pid/fd" > "$result/monitor.fds" 2>/dev/null || true
systemctl show "$name" -p MemoryMax -p MemorySwapMax -p CPUQuotaPerSecUSec -p CPUWeight -p TasksMax -p PrivateNetwork \
  -p ProtectHome -p RestrictAddressFamilies > "$result/limits"
least=$(free)
while systemctl is-active --quiet "$name"; do
  now=$(free); [ "$now" -ge "$least" ] || least=$now
  # The work of this host goes first.
  if [ "$now" -lt 2500 ] || [ "$(stall)" -ge 10 ]; then
    systemctl kill -s KILL "$name"; stop "memory of the host got short ($now MiB free, stall $(stall) %)"
  fi
  sleep 2
done
say "guest ended, least free memory $least MiB"
grep -q '^ISOLATION PASS' "$result/guest.log" || stop "the guest did not prove its isolation"
grep -q '^COUNTER PASS' "$result/guest.log" || stop "the counter did not prove itself"
grep -q '^GUEST END done' <(tr -d '\r' < "$result/guest.log") || stop "the guest ended early"
say "done"
