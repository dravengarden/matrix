# Boot the exact installation output with a fake registration and no account.
{ pkgs, installation }:
pkgs.testers.runNixOSTest {
  name = "matrix-next-install";
  nodes.guest = {
    virtualisation.restrictNetwork = true;
    virtualisation.memorySize = 3072;
    virtualisation.cores = 2;
    # A disk with less than 1 GiB free makes the service skip its copies.
    virtualisation.diskSize = 4096;
    systemd.packages = [ installation ];
    environment.systemPackages = [ pkgs.curl pkgs.caddy pkgs.jq pkgs.age pkgs.openssl pkgs.openssh ];
  };
  testScript = ''
    from datetime import timedelta

    guest.start()
    guest.wait_for_unit("multi-user.target")
    share = "${installation}/share/matrix-next"
    guest.succeed("${pkgs.systemd}/bin/systemd-sysusers ${installation}/lib/sysusers.d/matrix-next.conf")
    guest.succeed(f"${pkgs.python3}/bin/python3 ${./fixture.py} {share} ${../crates/signin/testdata/client.json}")
    guest.succeed("systemd-analyze verify matrix-next.service matrix-next-backup.timer matrix-next-backup.service")
    override = "/run/systemd/system/matrix-next.service.d/init.conf"
    guest.succeed(f"install -Dm644 {share}/init.conf {override} && systemctl daemon-reload")
    for name in ["service.json", "signin-key.json"]:
        path = f"/etc/matrix-next/{name}"
        guest.succeed(f"mv {path} {path}.missing")
        guest.fail("systemctl start matrix-next.service")
        guest.succeed(f"test ! -e /var/lib/matrix-next/store/ledger && mv {path}.missing {path}")
    guest.succeed("systemctl start matrix-next.service")
    guest.fail("systemctl start matrix-next.service")
    guest.succeed(f"rm {override} && systemctl daemon-reload && systemctl start matrix-next.service")
    guest.wait_for_open_port(8081)
    state = "/var/lib/matrix-next"
    guest.succeed("test $(ps -o user:32= -p $(systemctl show -p MainPID --value matrix-next)) = matrix-next")
    for folder in ["store", "witness", "signin", "backups"]:
        guest.succeed(f"test $(stat -c %U:%a {state}/{folder}) = matrix-next:700")
    guest.succeed(f"test -s {state}/store/ledger/ledger.sqlite && test -s {state}/witness/generation")
    guest.succeed("systemd-run --unit=test-proxy --setenv=PUBLIC_NAME=http://service.invalid:8080 "
                  f"${pkgs.caddy}/bin/caddy run --adapter caddyfile --config {share}/Caddyfile")
    guest.wait_for_open_port(8080)
    get = "curl -fsS -H 'Host: service.invalid' http://127.0.0.1:8080"
    guest.succeed(f"{get}/ | cmp - {share}/page/index.html")
    guest.succeed(f"{get}/sw.js | cmp - {share}/page/sw.js")
    guest.succeed(f"""grep -F 'data-old="off"' {share}/page/index.html >/dev/null""")
    guest.succeed(f"test ! -e {share}/old-off")
    enroll = get + "/api/machine/enroll --data-binary @/run/enroll.json"
    expected = guest.succeed("jq -r .service_id /etc/matrix-next/service.json").strip()
    assert expected.startswith("svc-") and len(expected) == 36
    assert guest.succeed(enroll + " | jq -r .service_id").strip() == expected
    guest.fail(enroll)
    health = get + "/healthz"
    guest.wait_until_succeeds(health + " | jq -e '.blocked == false and .last_backup_ms != null'")
    print("Service peak before pressure test:", guest.succeed("systemctl show matrix-next -p MemoryPeak"))
    initial = int(guest.succeed(health + " | jq .last_backup_ms"))
    copies = f"{state}/backups/ledger-without-witness-*.sqlite"
    guest.succeed("systemctl start matrix-next-backup.service")
    guest.succeed(f"test $(ls {copies} | wc -l) = 1")
    # Age only the disposable guest copy and accelerate the timer's first tick.
    guest.succeed(f"touch -d '2 hours ago' {copies}")
    guest.succeed("mkdir -p /run/systemd/system/matrix-next-backup.timer.d && "
                  "printf '[Timer]\\nOnActiveSec=1s\\nAccuracySec=1s\\n' >/run/systemd/system/matrix-next-backup.timer.d/fast.conf")
    guest.succeed("systemctl daemon-reload && systemctl start matrix-next-backup.timer")
    guest.wait_until_succeeds(health + f" | jq -e '.last_backup_ms > {initial}'", timeout=timedelta(seconds=25))
    guest.succeed(f"test $(ls {copies} | wc -l) = 2")
    guest.succeed(f"test -s {state}/backups/growth.json")
    # The service says how much room a copy and its encryption need.
    guest.succeed(f"n=$(stat -c %s {state}/store/ledger/ledger.sqlite); r=$(cat {state}/backups/room); "
                  "test $r -ge $((3 * n + (1 << 30))) && test $r -lt $((4 * n + (1 << 30) + (40 << 20)))")
    guest.succeed("systemctl restart matrix-next.service")
    guest.wait_until_succeeds(health + " | jq -e '.blocked == false'")
    # Without the translator's token the service runs and offers none.
    given = "/run/credentials/matrix-next.service/torres-token"
    guest.succeed(f'test "$(cat {given})" = missing')
    guest.succeed("cp -p /etc/matrix-next/service.json /run/without.json")
    guest.succeed(f"""jq '.settings_translation = {{address: "http://127.0.0.1:9", token_file: "{given}"}}' """
                  "/run/without.json >/etc/matrix-next/service.json")
    off = "journalctl -b -u matrix-next.service | grep -c 'translation is off'"
    guest.succeed("systemctl restart matrix-next.service")
    guest.wait_until_succeeds(health + " | jq -e '.blocked == false'")
    assert guest.succeed(off).strip() == "1"
    # A fault in its settings costs no more, and the check before a switch names it.
    checked = "${installation}/bin/service --check-config /etc/matrix-next/service.json"
    guest.succeed(checked)
    guest.succeed("cp -p /etc/matrix-next/service.json /run/with.json")
    guest.succeed("jq 'del(.settings_translation.address)' /run/with.json >/etc/matrix-next/service.json")
    guest.fail(f"{checked} 2>/run/named")
    guest.succeed("grep -F 'settings_translation.address is missing' /run/named")
    guest.succeed("systemctl restart matrix-next.service")
    guest.wait_until_succeeds(health + " | jq -e '.blocked == false'")
    assert guest.succeed(off).strip() == "2"
    guest.succeed("cp -p /run/with.json /etc/matrix-next/service.json")
    guest.succeed("umask 077; openssl rand -hex 32 >/etc/matrix-next/torres-token")
    guest.succeed("systemctl restart matrix-next.service")
    guest.wait_until_succeeds(health + " | jq -e '.blocked == false'")
    guest.succeed(f"cmp {given} /etc/matrix-next/torres-token")
    assert guest.succeed(off).strip() == "2"
    guest.fail("journalctl -b | grep -F -f /etc/matrix-next/torres-token")
    guest.succeed("cp -p /run/without.json /etc/matrix-next/service.json && systemctl restart matrix-next.service")
    guest.wait_until_succeeds(health + " | jq -e '.blocked == false'")
    rollback = f"{share}/rollback /run/saved.json ${installation}"
    guest.succeed("cp /etc/matrix-next/service.json /run/saved.json && echo >> /run/saved.json")
    guest.fail(rollback)
    guest.succeed("systemctl stop matrix-next-backup.timer matrix-next.service")
    guest.succeed("test $(systemctl show -p Result --value matrix-next.service) = success")
    # Only change the command in this guest. Keep the packaged limits and
    # restart policy. Refuse to run the memory filler without the hard cap.
    # Keep panic on global exhaustion, allow a local cgroup OOM kill.
    guest.succeed("sysctl -w vm.panic_on_oom=1")
    show = "systemctl show matrix-next.service --value -p "
    assert guest.succeed(show + "MemoryMax").strip() == "1073741824"
    assert guest.succeed(show + "MemorySwapMax").strip() == "268435456"
    assert guest.succeed(show + "MemoryHigh").strip() == "infinity"
    guest.succeed("printf '[Service]\\nExecStart=\\nExecStart=%s\\n' "
                  "'${pkgs.python3}/bin/python3 ${./pressure.py} ${installation}/bin/service --config %d/service.json' "
                  ">/run/systemd/system/matrix-next.service.d/pressure.conf")
    guest.succeed("systemctl daemon-reload && systemctl start matrix-next.service")
    guest.wait_until_succeeds(health + " | jq -e '.blocked == false'", timeout=timedelta(seconds=40))
    assert guest.succeed(show + "NRestarts").strip() == "1"
    guest.succeed("test -s /var/lib/matrix-next/store/pressure-test")
    guest.succeed("journalctl -b -u matrix-next.service | grep -F 'oom-kill'")
    guest.succeed("systemctl stop matrix-next.service")
    # Seed only the stopped disposable guest, after the last service start.
    store = f"${pkgs.sqlite}/bin/sqlite3 {state}/store/ledger/ledger.sqlite"
    guest.succeed(f"""{store} "
      INSERT INTO service_ops VALUES('n-edit','one',X'00','attempt');
      INSERT INTO service_replacements VALUES('n-edit','one','replacement');
      INSERT INTO service_sessions VALUES('n-project',X'7B7D');
      INSERT INTO service_projects VALUES('n-project','test','/source',NULL,NULL);
      INSERT INTO service_runs(session,revision,epoch,worker) VALUES('n-project',1,1,'worker');" """)
    guest.fail(rollback + " >/run/refusal 2>&1")
    guest.succeed("grep n-edit /run/refusal && grep n-project /run/refusal")
    guest.fail("cmp /run/saved.json /etc/matrix-next/service.json")
    guest.succeed(f"""{store} "INSERT INTO service_dropped VALUES('n-edit','one','withdraw');" """)
    guest.fail(rollback)
    guest.succeed(f"""{store} "UPDATE service_runs SET exited=1 WHERE session='n-project';" """)
    # The synthetic operation and registration above are deliberately undecodable.
    guest.fail(rollback)
    guest.succeed(f"""{store} "
      DELETE FROM service_dropped WHERE session='n-edit';
      DELETE FROM service_replacements WHERE session='n-edit';
      DELETE FROM service_ops WHERE session='n-edit';
      DELETE FROM service_runs WHERE session='n-project';
      DELETE FROM service_projects WHERE session='n-project';
      DELETE FROM service_sessions WHERE session='n-project';" """)
    # This account-free fixture never ran the lazy native login installer.
    guest.succeed(f"{store} <${../crates/service-core/src/host/login/schema.sql}")
    guest.succeed(rollback)
    guest.succeed("cmp /run/saved.json /etc/matrix-next/service.json")
    guest.succeed("mkdir -p /opt/matrix-next/releases/test"
                  " && ln -s ${installation} /opt/matrix-next/releases/test/service"
                  " && ln -s releases/test /opt/matrix-next/current")
    guest.succeed("systemd-analyze verify matrix-next-upload.service matrix-next-upload.timer")
    print(guest.succeed(f"${pkgs.python3}/bin/python3 -u ${./upload-test.py} {share}/upload"))
  '';
}
