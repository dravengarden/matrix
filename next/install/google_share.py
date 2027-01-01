"""Offline preparation for sharing one existing Google account. No host or login calls."""
import base64
import copy
import hashlib
import json
from pathlib import Path


def need(ok, reason):
    if not ok:
        raise ValueError(reason)


def sha(data):
    return 'sha256:' + hashlib.sha256(data).hexdigest()


def portable(contract):
    """Match wire/provider_account/portable_contract.rs for the signed v1 document.
    Preserve the typed field order and refuse a different serialization or recipe.
    """
    def fingerprint():
        return sha(json.dumps(auth, separators=(',', ':'), ensure_ascii=False).encode())

    auth = copy.deepcopy(contract['authentication'])
    need(fingerprint() == contract['compatibility']['auth_contract_fingerprint'], 'full fingerprint')
    need((auth['schema_version'], auth['portable_schema'], auth['projection_schema'], auth['refresh'])
         == (1, 'antigravity-auth-v1', 'antigravity-home-v1', 'compare_and_swap'), 'Google contract')
    twin, native = auth['methods']
    need(twin['id'] == 'google-account' and not twin.get('native_identity')
         and native['id'] == 'google-subscription' and native.get('native_identity')
         and twin['executor'] == native['executor'] and twin['required_bundle_keys'] == native['required_bundle_keys'],
         'Google methods')
    auth['methods'] = [twin]
    return fingerprint()


def prepare(directory, target):
    """Stage alongside the native wrapper after verifying the package against Machine trust.
    The operator separately grants the new right. Never re-sign or change release.json.
    """
    directory, target = Path(directory), Path(target)
    grant = json.loads((directory / 'antigravity.grant.json').read_bytes())
    files = {}
    for name in ('manifest', 'program', 'release'):
        data = (directory / 'antigravity' / (name + '.json')).read_bytes()
        need(grant[name + '_sha256'] == sha(data), 'wrapper digest ' + name)
        files[name] = data
    manifest, program, desired = map(json.loads, files.values())
    release = desired['release']
    body = base64.b64decode(desired['package_base64'], validate=True)
    need(sha(body) == release['package_digest'], 'signed package digest')
    contract = json.loads(body)['payload']['contract']['manifest']
    pin = portable(contract)
    need(grant['id'] == manifest['id'] == release['plugin_id'] == 'antigravity'
         and grant['publisher'] == release['publisher'] == program['publisher']
         and desired['publisher_public_key'] == grant['public_key']
         and release['signature'] and release['plugin_version'] == manifest['version']
         and program['method'] == 'google-subscription' and 'portable_fingerprint' not in program
         and manifest['requested_rights'] == grant['rights'] == ['start_worker', 'login'], 'native grant')
    grant['rights'] = manifest['requested_rights'] = grant['rights'] + ['service_login']
    program['portable_fingerprint'] = pin
    target.mkdir()
    wrapper, pack = target / 'antigravity', target / 'pack'
    wrapper.mkdir()
    pack.mkdir()
    for name, value in [('manifest', manifest), ('program', program)]:
        files[name] = (json.dumps(value, indent=2) + '\n').encode()
        grant[name + '_sha256'] = sha(files[name])
    for name, data in files.items():
        (wrapper / (name + '.json')).write_bytes(data)
    (target / 'antigravity.grant.json').write_text(json.dumps(grant))
    (pack / 'manifest.json').write_bytes(files['manifest'])
    parts = (b'manifest.json', files['manifest'])
    return hashlib.sha256(b''.join(len(s).to_bytes(8, 'big') + s for s in parts)).hexdigest()


def native(before, scope, machine):
    """Prepare the single native Google placement for the six-place Machine."""
    c = copy.deepcopy(before)
    a = c['accounts'][scope]
    need(a['provider'] == 'antigravity' and not a.get('one_sign_in')
         and a['place']['machine'] == machine and machine in c['machines']
         and a['policy']['places'] == [a['place']] and not a['plugin'].get('places'),
         'unexpected native placement')
    for layer in ('policy', 'plugin'):
        limits = a[layer]['limits']
        need((limits['sessions_at_once'], limits['turns_at_once']) == (2, 2),
             'unexpected native limits')
    for layer in ('policy', 'plugin'):
        a[layer]['limits'].update(sessions_at_once=6, turns_at_once=6)
    return c


def switch(cfg, scope, alias, machines, target, digest, floor):
    """Pure settings transformation. Caller must still run kit/check_places.py
    against the independent operator approval, worker guard and --check-config.
    """
    near, far = machines
    c = copy.deepcopy(cfg)
    a = c['accounts'][scope]
    first = c['account']
    need(near != far and {near, far} <= c['machines'].keys()
         and a['provider'] == 'antigravity' and a['place']['machine'] == near
         and near in c['floors'] and far not in c['floors']
         and not c.get('shared_provider_machines') and not a.get('one_sign_in')
         and first['provider'] == 'codex' and first['place'] == a['place']
         and first['one_sign_in'] == c['scope'] and c['account_vault'], 'unexpected placements')
    need(scope < alias and alias not in c['accounts'] and alias != c['scope'], 'secondary scope')
    other, = [row for row in c['accounts'].values()
              if row.get('one_sign_in') == c['scope'] and row['provider'] == 'codex'
              and row['place']['machine'] == far]
    need(a['generation'] == other['generation'] and a['policy']['places'] == [a['place']]
         and not a['plugin'].get('places'), 'unexpected worker or policy')
    plugin, = [p for p in c['plugins'] if c['provider_kinds'].get(p['digest']) == 'antigravity']
    need(plugin['effects'] == {'start_worker': 'lookup', 'login': 'never_repeat'}
         and c['provider_kinds'].get(digest, 'antigravity') == 'antigravity'
         and digest != plugin['digest'], 'unexpected Google pack')
    c['shared_provider_machines'] = [near, far]
    c['provider_kinds'][digest] = 'antigravity'  # Keep the old digest for existing threads.
    plugin.update(directory=str(target / 'pack'), digest=digest)
    plugin['effects']['service_login'] = 'never_repeat'
    a.update(one_sign_in=scope, service_signer=first['service_signer'],
             provider_directory=str(target / 'antigravity'),
             provider_policy=str(target / 'antigravity.grant.json'))
    # One account across both places. Service also checks the local
    # authenticated announcement before each start.
    for layer in ('policy', 'plugin'):
        a[layer]['limits'].update(sessions_at_once=8, turns_at_once=8)
    a['policy']['places'] = [a['place'], other['place']]
    c['accounts'][alias] = {**copy.deepcopy(a), 'place': other['place'], 'cwd': other['cwd']}
    c['floors'][far] = {'path': str(floor), 'digest': hashlib.sha256(floor.read_bytes()).hexdigest()}
    return c


def back(actual, before, scope, alias, machines, target, digest, floor):
    """Restore the native settings on the FIXED service. No key or vault operations.

    Waking a native session under the shared manifest updates its registration.
    Retain the kind only, never the grant, paths, active pack or extra places.
    Refuse drift instead of overwriting unrelated settings with an old snapshot.
    """
    expected = switch(before, scope, alias, machines, target, digest, floor)
    need(actual == expected, 'service settings changed since Google activation')
    result = copy.deepcopy(before)
    result['provider_kinds'][digest] = 'antigravity'
    return result
