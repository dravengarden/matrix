# Only the root setup of the disposable NixOS guest runs this script.
set -euo pipefail
test -f /run/real-program-guest
systemd-detect-virt --vm >/dev/null
test "$(cat /sys/class/net/eth0/operstate)" = down
umask 077
mkdir /run/test-floor
cd /run/test-floor
# The Machine's UDP connect only asks the kernel to select a source address.
# No gateway and no route off the guest.
ip link add offline type dummy
ip address add 192.0.2.10/32 dev offline
ip link set offline up
ip route add 1.1.1.1/32 dev offline src 192.0.2.10
if [[ ${1:-} == restore ]]; then
    cp /var/lib/policy restored.toml
    ln -sfn "$(nix-store --add restored.toml)" /etc/guest-floor
    cmp /var/lib/policy /etc/guest-floor
    pin=$(cut -d" " -f2 /var/lib/story/antigravity/state/identity_ed25519.pub | base64 -d | sha256sum | cut -d" " -f1)
    grep -q "$pin" restored.toml
    exit
fi
ssh-keygen -q -t ed25519 -N '' -C cowboy-machine -f identity_ed25519
pin=$(cut -d' ' -f2 identity_ed25519.pub | base64 -d | sha256sum | cut -d' ' -f1)
cat > floor.toml <<POLICY
version = 1
enrollment_key_sha256 = "$pin"
deny_vendors = ["anthropic"]
[vendor.google]
ipv4_egress = "192.0.2.10"
require_network = "ipv4_only_v1"
POLICY
# The Machine reads an immutable key-pinned file. Separately verify the
# fixture issuer's detached signature before installing that exact file.
ssh-keygen -q -t ed25519 -N '' -f issuer
echo "fixture $(cat issuer.pub)" > allowed
ssh-keygen -Y sign -f issuer -n guest-policy floor.toml
ssh-keygen -Y verify -f allowed -I fixture -n guest-policy -s floor.toml.sig < floor.toml
store=$(nix-store --add floor.toml)
cmp "$store" floor.toml
ln -s "$store" /etc/guest-floor
install -d -o fixture -m700 /run/fixture-identity
install -o fixture -m600 identity_ed25519 identity_ed25519.pub /run/fixture-identity/
