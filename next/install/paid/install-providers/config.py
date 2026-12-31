"""Build a private configuration from approved release files. No credential input."""
from pathlib import Path
import base64,copy,hashlib,json,re,uuid,runpy

def require(ok):
    if not ok:raise ValueError("provider configuration mismatch")

def sha(b):return 'sha256:'+hashlib.sha256(b).hexdigest()

def add(previous,source,share,content,out,provider,scope,account,signer,*,machine,cwd,generation,exit_id,network):
    require(provider in ('codex-deepseek','deepseek-harness','claude-deepseek'))
    return build(previous,source,share,content,out,provider,scope,account,signer,
                 machine=machine,cwd=cwd,generation=generation,exit_id=exit_id,network=network)


def build(previous,source,share,content,out,provider,scope,account,signer,*,machine,cwd,generation,exit_id,network):
    require(provider in ('codex-deepseek','deepseek-harness','matrix-pi-openai','claude-deepseek'))
    shared = machine in previous.get("shared_provider_machines", [])
    require(provider != "claude-deepseek" or shared)
    if shared:
        require(Path(previous.get("account_vault","")).is_absolute())
    select=runpy.run_path(str(Path(__file__).with_name('placement.py')))['target']
    place=select(previous,machine,cwd,generation,exit_id,network)
    require(re.fullmatch('[A-Za-z0-9_-]{1,48}',scope) and scope!=previous['scope'])
    require(str(uuid.UUID(account))==account and Path(signer).is_absolute())
    cfg=copy.deepcopy(previous)
    accounts=cfg.setdefault('accounts',{})
    require(scope not in accounts and all(a['provider_account_id']!=account for a in [cfg['account'],*accounts.values()]))
    plugin=source/'next/plugins'/provider
    directory=share/('provider-'+provider)
    manifest=(directory/'manifest.json').read_bytes()
    require(manifest==(plugin/'manifest.json').read_bytes())
    release=json.loads((content/'plugin-release.json').read_bytes())
    require(release['plugin_id']==provider and release['plugin_version']==json.loads(manifest)['version'])
    public=' '.join((content/'publisher.pub').read_text().split()[:2])
    pkg=(content/'package.cowboy-plugin').read_bytes()
    bundle=(content/'plugin-hostbundle.json').read_bytes()
    require(sha(pkg)==release['package_digest'] and sha(bundle)==release['host_bundle_digest'])
    contract=json.loads((content/'package.cowboy-provider').read_bytes())
    require(json.loads(pkg)['payload']['contract']==contract)
    signed=contract['manifest']
    require(signed['id']==provider)
    if provider == "codex-deepseek":
        runpy.run_path(str(source/"next/plugins/prepare.py"))["verify"](provider,signed)
    if provider == "claude-deepseek":
        gateway_contract(source, signed)
    fingerprint=signed['compatibility']['auth_contract_fingerprint']
    result=out/scope
    result.mkdir(mode=0o700)
    grant=dict(id=provider,publisher=release['publisher'],public_key=public,rights=['start_worker','login','service_login'])
    files={'manifest':manifest,'program':(plugin/'program.json').read_bytes(),'release':json.dumps(dict(release=release,publisher_public_key=public,package_base64=base64.b64encode(pkg).decode(),host_bundle_base64=base64.b64encode(bundle).decode())).encode()}
    for key,data in files.items():
        (result/(key+'.json')).write_bytes(data)
        grant[key+'_sha256']=sha(data)
    policy=out/(scope+'.grant.json')
    with policy.open('x') as f:json.dump(grant,f)
    digest,=[d for d,name in map(str.split,(share/'digests').read_text().splitlines()) if name==directory.name]
    if digest not in cfg['provider_kinds']:
        cfg['plugins'].append(dict(directory=str(directory),digest=digest,effects=dict(start_worker='lookup',login='never_repeat',service_login='never_repeat')))
        cfg['provider_kinds'][digest]=provider if provider=='matrix-pi-openai' else 'deepseek'
    limits=json.loads((source/'next/host/accounts'/(provider+'.json')).read_bytes())
    limits.update(places=[place.copy()],own_login_allowed=True)
    accounts[scope]=dict(
        provider=provider, policy=limits, plugin=json.loads((plugin/'account.json').read_bytes()),
        admitted=True, place=place, cwd=cwd, generation=generation, provider_account_id=account,
        provider_version=release['plugin_version'], provider_generation_digest=release['artifact_digest'],
        auth_contract_fingerprint=fingerprint, provider_directory=str(result),
        provider_policy=str(policy), service_signer=str(signer))
    if shared:
        accounts[scope]["one_sign_in"] = scope
    else:
        # Preserve the original single-place installation on native sign-in.
        for field in ("policy", "plugin"):
            accounts[scope][field]["limits"].update(sessions_at_once=1, turns_at_once=1)
    return cfg


def gateway_contract(source, signed):
    # Exact old isolated CLI, with no subscription method or alternate gateway.
    old=json.loads((source/"plugins/claude-deepseek/provider.json").read_text())
    auth=signed["authentication"]
    require(signed["id"] == old["id"] == "claude-deepseek")
    require(auth == old["authentication"] and auth["portable_schema"] == "deepseek-api-key-v1"
            and auth["projection_schema"] == "claude-deepseek-gateway-v1"
            and [m["id"] for m in auth["methods"]] == ["api-key"])
    runtime=signed["runtime"]
    require(runtime == old["runtime"])
    env=runtime["environment"]
    require(env["DISABLE_LOGIN_COMMAND"] == "1" and
            env["ANTHROPIC_BASE_URL"] == {"source":"sidecar_url","sidecar":"deepseek-gateway"})
    require(all(r["retry_once_without_visible_update"] is False
                for r in runtime["behavior"]["error_rules"]))
