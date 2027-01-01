# The packaged companion under its units, with a stand-in for the provider.
{ pkgs, translator }:
pkgs.testers.runNixOSTest {
  name = "matrix-next-translator";
  nodes.guest = {
    virtualisation.restrictNetwork = true;
    virtualisation.memorySize = 1536;
    systemd.packages = [ translator ];
    environment.systemPackages = [ pkgs.curl pkgs.jq pkgs.nodejs_24 ];
    users.users.matrix-next = { isSystemUser = true; group = "matrix-next"; };
    users.groups.matrix-next = { };
    users.users.other = { isSystemUser = true; group = "other"; };
    users.groups.other = { };
  };
  testScript = ''
    import json
    from datetime import timedelta

    minute = timedelta(seconds=60)
    unit = "matrix-next-translator"
    socket = f"/run/{unit}.sock"
    etc = f"/etc/{unit}"
    share = "${translator}/share/matrix-next-translator"
    guest.start()
    guest.wait_for_unit("multi-user.target")
    guest.succeed(f"${pkgs.systemd}/bin/systemd-sysusers ${translator}/lib/sysusers.d/{unit}.conf")
    guest.succeed(f"systemd-analyze verify {unit}.service {unit}.socket")
    print(guest.succeed(f"systemd-analyze security --no-pager {unit}.service | tail -1"))

    # Installed is not started: nothing listens until somebody starts the socket.
    guest.fail(f"systemctl is-active {unit}.socket")
    guest.fail(f"test -e {socket}")

    guest.succeed(f"systemd-run --unit=provider node {share}/fake-openai.js --serve 9911 2")
    guest.wait_for_open_port(9911)
    guest.succeed(f"install -dm700 {etc} && umask 077 && "
                  f"jq '.provider = \"http://127.0.0.1:9911/v1\"' {share}/settings.example.json >{etc}/settings.json")
    spent = f"/var/lib/{unit}-spent"
    guest.succeed(f"install -d -m 0700 -o {unit} -g {unit} {spent}")
    record = f"install -m 0600 -o {unit} -g {unit} /dev/null {spent}/spending.sqlite"
    owner, library = "a" * 64, "b" * 64
    words = "Keep the unmistakable `old --words` and 42 numbers."
    asked = {"library": library, "path": "c" * 64, "lineage": "reader", "revision": 1, "source": f"# Plan\n\n{words}\n",
             "frontmatter": False, "mode": "progressive", "focus": {"reader": "r", "seq": 1, "visible": [0, 1], "nearby": []}}
    guest.succeed(f"cat >/tmp/asked <<'EOF'\n{json.dumps(asked)}\nEOF")
    def ask(path, *more, user="matrix-next"):
        return (f"setpriv --reuid={user} --regid={user} --clear-groups curl -sS --fail --max-time 20 --unix-socket {socket} "
                f"-H 'x-torres-owner: {owner}' -H 'x-destination: 127.0.0.1:9911' {' '.join(more)} 'http://translator{path}'")
    opened = ask("/v1/translations", "--data-binary", "@/tmp/asked")
    usage = ask("/v1/usage")

    # Only the service reaches the socket. The first request starts the program.
    guest.succeed(f"systemctl start {unit}.socket")
    assert guest.succeed(f"stat -c %U:%a {socket}").strip() == "matrix-next:600"
    guest.fail(ask("/v1/usage", user="other"))
    guest.fail(f"systemctl is-active {unit}.service")

    # Without a key: it answers, says why, and what was deleted can still go.
    print(guest.succeed(usage))
    guest.succeed(f"systemctl is-active {unit}.service")
    guest.succeed(f"journalctl -u {unit} | grep -F 'nothing is translated'")
    guest.succeed(opened)
    guest.wait_until_succeeds(f"{opened} | jq -e '.degraded == \"authentication\"'", timeout=minute)
    guest.succeed(ask(f"/v1/documents?library={library}", "-X", "DELETE"))

    # A key alone is not enough: somebody has to begin the record of spending.
    guest.succeed(f"umask 077; echo a-key-that-is-none-at-all >{etc}/openai.key && systemctl restart {unit}.service")
    guest.succeed(opened)
    guest.succeed(f"journalctl -u {unit} | grep -F 'the record of spending is missing'")
    guest.fail(f"test -e {spent}/spending.sqlite")
    guest.succeed(record)

    # With a key, but the provider on this host: the unit lets nothing through.
    guest.succeed(f"systemctl restart {unit}.service")
    guest.succeed(opened)
    guest.wait_until_succeeds(f"{opened} | jq -e '.degraded == \"unavailable\"'", timeout=minute)
    guest.succeed(f"{opened} | jq -e '[.states[] | select(.status == \"verified\")] == []'")
    guest.succeed(f"mkdir -p /run/systemd/system/{unit}.service.d && "
                  f"printf '[Service]\nIPAddressAllow=127.0.0.1\n' >/run/systemd/system/{unit}.service.d/stand-in.conf && "
                  f"systemctl daemon-reload && systemctl restart {unit}.service")
    done = f"{opened} | jq -e '[.states[].status] == [\"verified\", \"verified\"]'"
    guest.wait_until_succeeds(done, timeout=minute)
    assert json.loads(guest.succeed(opened))["states"][1]["translation"] == "译文：" + words
    spent_before = json.loads(guest.succeed(usage))["day_micros"]
    # What was lost on the way counts in full: nobody knows whether it was paid.
    assert spent_before > 0
    # Another destination than the person agreed to gets nothing.
    guest.fail(opened.replace("x-destination: 127.0.0.1:9911", "x-destination: elsewhere.invalid"))

    # Stored for its user alone, and there after a crash, at no cost.
    state = f"/var/lib/{unit}"
    assert guest.succeed(f"stat -c %U:%a {state}").strip() == f"{unit}:700"
    guest.succeed(f"test -z \"$(find {state} -type f -perm /077)\"")
    guest.succeed(f"grep -rqa unmistakable {state}")
    guest.succeed(f"systemctl kill -s KILL {unit}.service")
    guest.wait_until_succeeds(done, timeout=minute)
    assert json.loads(guest.succeed(usage))["day_micros"] == spent_before
    guest.succeed(ask(f"/v1/documents?library={library}", "-X", "DELETE"))
    guest.fail(f"grep -rqa unmistakable {state}")
    guest.succeed(f"test $(stat -c %a {spent}/spending.sqlite) = 600")

    # Without the texts the sums are the same.
    guest.succeed(f"systemctl stop {unit}.service && rm -r {state}")
    assert json.loads(guest.succeed(usage))["day_micros"] == spent_before

    guest.fail("journalctl -b | grep -F -e a-key-that-is-none -e unmistakable")
    peak = int(guest.succeed(f"systemctl show -P MemoryPeak {unit}.service"))
    print("Peak in MiB:", peak >> 20)
    # Off again: the socket and the program go, the store stays.
    guest.succeed(f"systemctl stop {unit}.socket {unit}.service")
    guest.fail(usage)
    guest.succeed(f"test -s {state}/translations.sqlite")
    guest.succeed(f"test \"$(systemctl show -P Result {unit}.service)\" = success")
  '';
}
