#!/bin/bash
# Process 1 of the disposable guest. It ends the machine in every case.
export PATH=/bin
finish() { sync; echo "GUEST END $1"; sleep 1; echo o > /proc/sysrq-trigger; sleep 60; }
trap 'finish failed' EXIT
set -eu
mount -t proc proc /proc
mount -t sysfs sys /sys
mount -t devtmpfs dev /dev 2>/dev/null || true
mkdir -p /dev/shm
mount -t tmpfs tmp /dev/shm
mount -t tmpfs run /run
mount -t tmpfs -o mode=1777 tmp /tmp
for module in virtio_pci virtio_blk squashfs; do modprobe "$module"; done
for _ in $(seq 50); do [ -b /dev/vda ] && break; sleep .1; done
mount -t squashfs -o ro,nosuid,nodev /dev/vda /app
echo 1 > /proc/sys/kernel/sysrq
# Before any program starts: no way out of this machine.
python3 /guest/isolated.py
ip link set lo up
echo 0 > /proc/sys/net/ipv4/ip_unprivileged_port_start
install -d -o person -g person -m 700 /home/person
# The counter reads here which answer the case wants.
install -d -o person -g person -m 755 /run/person
install -d -o counter -g counter -m 755 /run/counter
# A certificate authority that exists only in this guest.
cd /run/counter
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 30 -subj /CN=guest \
  -addext basicConstraints=critical,CA:TRUE -addext keyUsage=critical,keyCertSign,cRLSign -keyout ca.key -out ca.pem 2>/dev/null
chown counter ca.key
mkdir -p /etc/ssl/certs
cp ca.pem /etc/ssl/certs/ca-certificates.crt
cp ca.pem /etc/ssl/cert.pem
setpriv --reuid=1001 --regid=1001 --clear-groups python3 -u /guest/counter.py &
for _ in $(seq 100); do [ -e /run/counter/ready ] && break; sleep .1; done
test -e /run/counter/ready
setpriv --reuid=1000 --regid=1000 --clear-groups --no-new-privs python3 -u /guest/driver.py
# The same look again: nothing appeared while the programs ran.
python3 /guest/isolated.py
trap - EXIT
finish done
