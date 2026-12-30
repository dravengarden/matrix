# The offline guest for the official program. The result is one directory:
# a kernel, an initrd that holds the whole system, and the monitor with its
# closure. The program itself is not part of it. It arrives as a read-only
# disk, made on the one host that may hold it.
{ pkgs, repository }:
let
  inherit (pkgs) lib;
  kernel = pkgs.linuxPackages.kernel;
  modules = pkgs.makeModulesClosure {
    kernel = kernel.modules or kernel;
    firmware = pkgs.emptyDirectory;
    # Nothing here can drive a network card.
    rootModules = [ "virtio_pci" "virtio_blk" "squashfs" ];
  };
  tools = pkgs.buildEnv {
    name = "guest-tools";
    paths = with pkgs; [ bashInteractive coreutils findutils gnugrep gitMinimal iproute2 kmod openssl procps python3 util-linux ];
    pathsToLink = [ "/bin" ];
  };
  libraries = [ pkgs.glibc pkgs.stdenv.cc.cc.lib ];
  # The environment of the reviewed package, not a copy of it by hand.
  environment = pkgs.runCommand "claude-environment.json" { nativeBuildInputs = [ pkgs.python3 ]; } ''
    python3 ${repository}/next/plugins/claude-code/source.py source
    python3 -c 'import json; print(json.dumps(json.load(open("source/provider.json"))["runtime"]["environment"]))' > "$out"
  '';
  scripts = pkgs.runCommand "guest-scripts" { } ''
    mkdir "$out"
    cp ${./counter.py} "$out/counter.py"
    cp ${./driver.py} "$out/driver.py"
    cp ${./isolated.py} "$out/isolated.py"
    cp ${../endpoint.py} "$out/endpoint.py"
    cp ${environment} "$out/environment.json"
    cp ${./init.sh} "$out/init.sh"
  '';
  closure = pkgs.closureInfo { rootPaths = [ tools modules scripts ] ++ libraries; };
  initrd = pkgs.runCommand "official-initrd" { nativeBuildInputs = [ pkgs.cpio pkgs.zstd pkgs.glibc.bin ]; } ''
    mkdir -p root/{nix/store,proc,sys,dev,run,tmp,etc,home,app,lib64,usr/bin,root}
    xargs cp -a -t root/nix/store < ${closure}/store-paths
    ln -s ${tools}/bin root/bin
    ln -s ${tools}/bin/env root/usr/bin/env
    ln -s ${modules}/lib root/lib
    ln -s ${pkgs.glibc}/lib/ld-linux-x86-64.so.2 root/lib64/
    ln -s ${scripts} root/guest
    ln -s ${scripts}/init.sh root/init
    # An unaltered foreign program finds its libraries as on its own system.
    printf '%s\n' ${lib.concatMapStringsSep " " (p: "${lib.getLib p}/lib") libraries} > ld.conf
    chmod -R u+w root${pkgs.glibc}/etc
    ldconfig -X -f ld.conf -C root${pkgs.glibc}/etc/ld.so.cache
    echo 'root:x:0:0::/root:/bin/bash' > root/etc/passwd
    echo 'person:x:1000:1000::/home/person:/bin/bash' >> root/etc/passwd
    echo 'counter:x:1001:1001::/run:/bin/bash' >> root/etc/passwd
    printf 'root:x:0:\nperson:x:1000:\ncounter:x:1001:\n' > root/etc/group
    echo 'hosts: files dns' > root/etc/nsswitch.conf
    echo '127.0.0.1 localhost' > root/etc/hosts
    echo 'nameserver 127.0.0.1' > root/etc/resolv.conf
    chmod +x root${scripts}/init.sh || true
    (cd root && find . -print0 | cpio --null --quiet -o -H newc -R 0:0) | zstd -9 > "$out"
  '';
  monitor = pkgs.cloud-hypervisor;
  store = pkgs.closureInfo { rootPaths = [ monitor ]; };
in pkgs.runCommand "official-guest" { passthru = { inherit initrd modules; }; } ''
  mkdir -p "$out/store"
  cp ${kernel}/bzImage "$out/kernel"
  cp ${initrd} "$out/initrd"
  xargs cp -a -t "$out/store" < ${store}/store-paths
  echo ${monitor}/bin/cloud-hypervisor > "$out/monitor"
  cp ${./host.sh} "$out/host.sh"
  # Which network drivers the guest could load. The list must be empty.
  find ${modules} -path '*/drivers/net/*' > "$out/network-drivers"
  test ! -s "$out/network-drivers"
  (cd "$out" && find . -type f ! -name SHA256SUMS -print0 | sort -z | xargs -0 sha256sum > SHA256SUMS)
''
