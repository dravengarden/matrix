"""Publish only immutable application files, then verify the public deployment."""
import argparse
import base64
import gzip
import hashlib
import json
import os
import re
import subprocess
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import HTTPRedirectHandler, Request, build_opener

HERE = Path(__file__).parent
LIMIT = 25 * 1024 * 1024
COUNT = 20_000
USER_AGENT = "Static-Asset-Verifier/1.0"
# Wrangler OAuth scopes for account discovery, zone lookup and publishing
# the Worker and its custom route. Public DNS requires no account permission.
REQUIRED = ("account:read", "zone:read", "workers_scripts:write", "workers_routes:write")
RESOLVERS = ("https://dns.google/resolve", "https://cloudflare-dns.com/dns-query")
QUESTIONS = {"A": 1, "AAAA": 28, "CNAME": 5}
TYPES = {
    ".js": ("application/javascript", "text/javascript"),
    ".css": ("text/css",),
    ".woff": ("font/woff",),
    ".woff2": ("font/woff2",),
    ".ttf": ("font/ttf",),
}
# The other fonts are packed already.
PACKABLE = (".js", ".css", ".ttf")
PACKED = "packed"
# What today's browsers ask for.
BROWSER = "gzip, deflate, br, zstd"


def origin(value):
    if not re.fullmatch(r"https://[a-z0-9]+(?:[.-][a-z0-9]+)*(?::[0-9]{1,5})?", value):
        raise ValueError("expected one HTTPS origin")
    return value


def files(page):
    folder = page / "assets"
    if folder.is_symlink():
        raise ValueError("unexpected assets link")
    for file in sorted(folder.iterdir()):
        if (file.is_symlink() or not file.is_file() or file.suffix not in TYPES
                or not re.fullmatch(r"[A-Za-z0-9_@.-]+-[A-Za-z0-9_-]{8,}\.[a-z0-9]+", file.name)
                or not 0 < file.stat().st_size <= LIMIT):
            raise ValueError(f"unexpected asset or size: {file}")
        yield file


def release_hashes(page, remote):
    html = (page / "index.html").read_text()
    if f'<meta name="matrix-bundle" content="{remote}">' not in html:
        raise ValueError("wrong release origin")
    blocks = re.findall(r'<script type="application/json" id="bundle-hashes">([^<]+)</script>', html)
    if len(blocks) != 1:
        raise ValueError("missing release manifest")
    own = json.loads(blocks[0])
    # Pages before this list name every kept file themselves.
    beside = page / "bundle-hashes.json"
    kept = json.loads(beside.read_text()) if beside.exists() else own
    if not own.items() <= kept.items():
        raise ValueError("the page and its bundle list differ")
    return kept


def unpacked(paths):
    """The digest of what each packed file holds, or None if nothing can be read."""
    held = subprocess.run(["node", HERE / "unpack.mjs", str(LIMIT)], text=True, check=True,
                          input="".join(f"{path}\n" for path in paths), stdout=subprocess.PIPE).stdout
    return {Path(path): digest for path, digest in json.loads(held).items()}


def packed_files(page, hashes):
    """The packed form of a file of this release, bound to the page's own list.
    The browser checks what it holds after unpacking, as for the plain file."""
    folder = page / PACKED
    if not folder.exists():
        return
    listed = json.loads((folder / "hashes.json").read_text())
    held = unpacked(folder / name for name in listed)
    for name, expected in sorted(listed.items()):
        file = folder / name
        data = file.read_bytes()
        if (file.is_symlink() or not name.endswith(".br") or f"assets/{name[:-3]}" not in hashes
                or Path(name[:-3]).suffix not in PACKABLE or not 0 < len(data) <= LIMIT
                or base64.b64encode(hashlib.sha256(data).digest()).decode() != expected):
            raise ValueError(f"unexpected packed file: {file}")
        if held[file] != hashes[f"assets/{name[:-3]}"]:
            raise ValueError(f"packed file holds other bytes: {file}")
        yield name, data


def stage(root, pages, remote, site):
    # The assembled service page already includes all retained generations.
    # An extra input cannot authorize a new public path, even a hashed name.
    allowed = release_hashes(pages[0], remote)
    config = json.loads((HERE / "wrangler.jsonc").read_text())
    config["routes"] = [{"pattern": remote.removeprefix("https://"), "custom_domain": True}]
    config["vars"] = {"PAGE_ORIGIN": site}
    (root / "wrangler.jsonc").write_text(json.dumps(config))
    (root / "host.js").write_bytes((HERE / "host.js").read_bytes())
    public = root / "public"
    (public / "assets").mkdir(parents=True)
    (public / PACKED).mkdir()
    hashes = {}
    for page in pages[:31]:
        for file in files(page):
            path = "assets/" + file.name
            data = file.read_bytes()
            digest = hashlib.sha256(data).hexdigest()
            if hashes.setdefault(path, digest) != digest:
                raise ValueError(f"two contents for {path}")
            if allowed.get("/" + path) != base64.b64encode(bytes.fromhex(digest)).decode():
                raise ValueError(f"absent or mismatched release hash for {path}")
            if len(hashes) > COUNT:
                raise ValueError("too many assets")
            (public / path).write_bytes(data)
    if not hashes:
        raise ValueError("empty release")
    if len(hashes) != len(allowed):
        raise ValueError("incomplete release")
    packed = {}
    for name, data in packed_files(pages[0], hashes):
        (public / PACKED / name).write_bytes(data)
        packed["assets/" + name[:-3]] = hashlib.sha256(data).hexdigest()
    if len(hashes) + len(packed) > COUNT:
        raise ValueError("too many assets")
    return hashes, packed


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


def verify(remote, site, hashes, packed):
    def check(path, asked="identity"):
        # The edge may pack a plain file for an older browser, never a packed one.
        allowed = {BROWSER: ("br",), "gzip": ("gzip", "identity")}.get(asked, ("identity",))
        request = Request(f"{remote}/{path}", headers={
            "User-Agent": USER_AGENT, "Origin": site, "Cache-Control": "no-cache",
            "Accept-Encoding": asked,
        })
        with build_opener(NoRedirect).open(request, timeout=20) as response:
            headers = response.headers
            coding = headers.get("Content-Encoding", "identity")
            body = response.read(LIMIT + 1)
            exposed = {name.strip().lower() for name in
                       headers.get("Access-Control-Expose-Headers", "").split(",")}
            required = {"access-control-allow-origin", "cross-origin-resource-policy", "x-content-type-options"}
            if (not required.issubset(exposed) or response.status != 200 or headers.get_content_type() not in TYPES[Path(path).suffix]
                    or headers.get("Access-Control-Allow-Origin") != site
                    or headers.get("Cross-Origin-Resource-Policy") != "cross-origin"
                    or headers.get("X-Content-Type-Options") != "nosniff"
                    or "immutable" not in headers.get("Cache-Control", "")
                    or coding not in allowed
                    or hashlib.sha256(gzip.decompress(body) if coding == "gzip" else body).hexdigest()
                    != (packed if coding == "br" else hashes)[path]):
                raise ValueError(f"public verification failed for {path}")

    def absent(path):
        try:
            build_opener(NoRedirect).open(Request(f"{remote}/{path}", headers={
                "User-Agent": USER_AGENT, "Accept-Encoding": BROWSER}), timeout=20).close()
        except HTTPError as error:
            error.close()
            if error.code == 404:
                return
        raise ValueError(f"public verification failed: {path} is not a public path")

    with ThreadPoolExecutor(max_workers=8) as pool:
        list(pool.map(check, hashes))
        list(pool.map(lambda path: check(path, BROWSER), packed))
        list(pool.map(lambda path: check(path, "gzip"), list(packed)[:20]))
    for name in list(packed)[:1]:
        absent(f"{PACKED}/{name.removeprefix('assets/')}.br")
    absent(f"{PACKED}/hashes.json")


def check_profile(root, env):
    try:
        result = subprocess.run(["wrangler", "whoami", "--json"], cwd=root, env=env,
                                stdin=subprocess.DEVNULL, capture_output=True, check=True)
        profile = json.loads(result.stdout)
        scopes = profile.get("tokenPermissions")
        if (profile.get("loggedIn") is not True or not isinstance(scopes, list)
                or not all(isinstance(scope, str) for scope in scopes)):
            raise ValueError
    except (OSError, ValueError, AttributeError, subprocess.CalledProcessError):
        raise ValueError("Cannot confirm the Wrangler profile permissions. Required permissions are "
                         + ", ".join(REQUIRED) + ".") from None
    missing = [scope for scope in REQUIRED if scope not in scopes]
    if missing:
        raise ValueError("The Wrangler profile lacks " + ", ".join(missing) + ". Deployment stopped.")


def require_unused(host):
    # Public HTTPS requests have no account headers. Even NXDOMAIN can
    # include an existing alias whose target is missing, so reject answers.
    dns = build_opener(NoRedirect())
    for resolver in RESOLVERS:
        for kind, number in QUESTIONS.items():
            request = Request(f"{resolver}?name={host}&type={kind}", headers={
                "User-Agent": USER_AGENT, "Accept": "application/dns-json",
            })
            try:
                with dns.open(request, timeout=10) as response:
                    if response.status != 200:
                        raise ValueError
                    data = json.load(response)
                question, = data["Question"]
                if (data["Status"] != 3 or data["TC"] is not False
                        or data.get("Answer", []) != [] or data.get("error")
                        or question["name"].lower().removesuffix(".") != host
                        or type(question["type"]) is not int or question["type"] != number):
                    raise ValueError
            except (OSError, ValueError, TypeError, KeyError, AttributeError):
                raise ValueError(f"{resolver} did not confirm NXDOMAIN for {host} ({kind}). "
                                 "Deployment stopped.") from None


def inventory(root, env, host, worker):
    # Use only the selected Wrangler profile. Never send its bearer token to
    # a configurable origin, a redirect, a log or the deployment directory.
    auth = subprocess.run(["wrangler", "auth", "token", "--json"], cwd=root, env=env,
                          check=True, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE)
    token = json.loads(auth.stdout)["token"]
    api = build_opener(NoRedirect())

    def rows(path):
        request = Request("https://api.cloudflare.com/client/v4/" + path, headers={
            "User-Agent": USER_AGENT, "Authorization": "Bearer " + token,
        })
        try:
            with api.open(request, timeout=20) as response:
                data = json.load(response)
        except HTTPError as error:
            if error.code not in (401, 403):
                raise
            right = "zone:read" if path.startswith("zones?") else "workers_scripts:write"
            raise ValueError(f"Cloudflare denied the name check. Check {right} for this account.") from None
        info = data.get("result_info") or {}
        if (data.get("success") is not True or not isinstance(data.get("result"), list)
                or info.get("total_pages", 1) > 1 or info.get("cursor")
                or info.get("total_count", 0) > len(data["result"])):
            raise ValueError("incomplete name check")
        return data["result"]

    zone_name = host.split(".", 1)[1]
    zone, = rows("zones?name=" + zone_name)
    account = zone["account"]["id"]
    if zone["name"] != zone_name or not all(re.fullmatch("[a-f0-9]{32}", key)
                                            for key in (account, zone["id"])):
        raise ValueError("unexpected zone")
    prefix = f"accounts/{account}/workers/"
    scripts = [s for s in rows(prefix + "scripts") if s["id"] == worker]
    domains = rows(prefix + "domains?hostname=" + host)
    if domains:
        if (len(domains) != 1 or len(scripts) != 1 or domains[0].get("hostname") != host
                or domains[0].get("service") != worker or domains[0].get("zone_id") != zone["id"]
                or not domains[0].get("id")):
            raise ValueError("The custom domain is not confirmed as belonging to this Worker.")
    else:
        require_unused(host)
    return {
        "account": account, "worker": worker, "host": host,
        "scripts": [[s.get("tag"), s["created_on"]] for s in scripts],
        "domains": [[d["id"], d["service"]] for d in domains],
    }


def deploy(root, env, host, allow_existing):
    path = root / "wrangler.jsonc"
    config = json.loads(path.read_text())
    name = config["name"]
    receipt = Path(".published-assets.json")
    check_profile(root, env)
    before = inventory(root, env, host, name)
    occupied = any(before[k] for k in ("scripts", "domains"))
    owned = receipt.exists() and json.loads(receipt.read_text()) == before
    if occupied and not owned and not allow_existing:
        raise ValueError("Worker or DNS name already in use. Check ownership before --allow-existing")
    # Bind deployment to exactly the account checked above.
    config["account_id"] = before["account"]
    path.write_text(json.dumps(config))
    subprocess.run(["wrangler", "deploy", "--config", "wrangler.jsonc"],
                   cwd=root, check=True, stdin=subprocess.DEVNULL, env=env)
    if not occupied:
        after = inventory(root, env, host, name)
        if (after["account"] != before["account"] or len(after["scripts"]) != 1
                or len(after["domains"]) != 1 or after["domains"][0][1] != name):
            raise ValueError("cannot confirm the newly published names")
        receipt.write_text(json.dumps(after))


def main():
    parser = argparse.ArgumentParser(description=__doc__, epilog="Required Wrangler permissions: " + ", ".join(REQUIRED))
    flags = parser.add_mutually_exclusive_group()
    flags.add_argument("--verify-only", action="store_true")
    flags.add_argument("--allow-existing", action="store_true")
    parser.add_argument("remote", type=origin)
    parser.add_argument("site", type=origin)
    parser.add_argument("pages", type=Path, nargs="+", help="newest first")
    args = parser.parse_args()
    if args.remote == args.site or ":" in args.remote[8:]:
        parser.error("expected a separate custom domain without a port")
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        hashes, packed = stage(root, args.pages, args.remote, args.site)
        Path("SHA256SUMS").write_text("".join(f"{v}  {k}\n" for k, v in sorted(
            {**hashes, **{f"packed/{k.removeprefix('assets/')}.br": v for k, v in packed.items()}}.items())))
        if not args.verify_only:
            # The publishing profile is independent of service deployment.
            # Do not forward host agents, runtime settings or service credentials.
            env = {key: os.environ[key] for key in (
                "PATH", "HOME", "XDG_CONFIG_HOME", "CLOUDFLARE_AUTH_PROFILE",
                "WRANGLER_SEND_METRICS", "SSL_CERT_FILE", "LANG",
            ) if key in os.environ}
            deploy(root, env, args.remote.removeprefix("https://"), args.allow_existing)
        verify(args.remote, args.site, hashes, packed)
        print(f"Verified {len(hashes)} public files, {len(packed)} of them also packed")


if __name__ == "__main__":
    try:
        main()
    except ValueError as error:
        raise SystemExit(str(error)) from None
