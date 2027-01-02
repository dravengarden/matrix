"""Offline preparation for sharing one existing Google account. No host or login calls.

`switch` shares it between the first two Machines, `add` gives it to one more at any
time later, without a new sign-in, and `remove` takes that one away again.
"""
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


PAIR = 8  # The places of the first two Machines together.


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
         and not a.get('one_sign_in')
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
    # Other providers may be shared already, on the same Machines or others.
    listed = c.get('shared_provider_machines', [])
    c['shared_provider_machines'] = listed + [m for m in (near, far) if m not in listed]
    c['provider_kinds'][digest] = 'antigravity'  # Keep the old digest for existing threads.
    plugin.update(directory=str(target / 'pack'), digest=digest)
    plugin['effects']['service_login'] = 'never_repeat'
    a.update(one_sign_in=scope, service_signer=first['service_signer'],
             provider_directory=str(target / 'antigravity'),
             provider_policy=str(target / 'antigravity.grant.json'))
    # One account across both places. Service also checks the local
    # authenticated announcement before each start.
    for layer in ('policy', 'plugin'):
        a[layer]['limits'].update(sessions_at_once=PAIR, turns_at_once=PAIR)
    a['policy']['places'] = [a['place'], other['place']]
    c['accounts'][alias] = {**copy.deepcopy(a), 'place': other['place'], 'cwd': other['cwd']}
    c['floors'][far] = {'path': str(floor), 'digest': hashlib.sha256(floor.read_bytes()).hexdigest()}
    return c


def seats_changed(rows, scope, by):
    """One number for the whole account. Each Machine also keeps its own, which it announces."""
    for layer in ('policy', 'plugin'):
        limits = rows[scope][layer]['limits']
        new = {name: limits[name] + by for name in ('sessions_at_once', 'turns_at_once')}
        need(min(new.values()) > 0, 'seats of the Machine')
        for row in rows.values():
            row[layer]['limits'] = {**limits, **new}


def shared_rows(c, scope):
    rows = {k: a for k, a in c['accounts'].items() if a.get('one_sign_in') == scope}
    need(scope in rows and all(a['provider'] == 'antigravity' and a['policy'] == rows[scope]['policy']
                               and a['plugin'] == rows[scope]['plugin'] for a in rows.values()),
         'no shared Google account')
    return rows


def add(cfg, scope, alias, place, cwd, generation, floor, seats):
    """Pure. One more Machine for the account that is already shared. The service sends it
    the stored sign-in once its exit is proven. `seats` is what this Machine announces.
    The operator lists the Machine in approved-provider-machines.json before.
    """
    c = copy.deepcopy(cfg)
    rows, machine = shared_rows(c, scope), place['machine']
    need(scope < alias and alias not in c['accounts'] and alias != c['scope'], 'secondary scope')
    need(machine in c['machines'] and place['network'] and place['exit']
         and machine not in [a['place']['machine'] for a in rows.values()], 'unexpected placement')
    need(isinstance(seats, int) and 1 <= seats <= 10, 'seats of the Machine')
    entry = {'path': str(floor), 'digest': hashlib.sha256(floor.read_bytes()).hexdigest()}
    there = c['floors'].setdefault(machine, entry)
    need({k: there[k] for k in entry} == entry, 'the Machine has another floor')
    c['accounts'][alias] = {**copy.deepcopy(rows[scope]), 'place': copy.deepcopy(place),
                            'cwd': cwd, 'generation': generation}
    rows = shared_rows(c, scope)
    for row in rows.values():
        row['policy']['places'].append(copy.deepcopy(place))
    seats_changed(rows, scope, seats)
    if machine not in c['shared_provider_machines']:
        c['shared_provider_machines'].append(machine)
    return c


def remove(cfg, scope, alias, seats):
    """Pure. Takes one added Machine away again, the others notice nothing. The service then
    clears its copy. Keep the Machine enrolled until the account no longer waits for it.
    `seats` is what each added Machine announces, by alias, so that a wrong number shows.
    """
    c = copy.deepcopy(cfg)
    rows = shared_rows(c, scope)
    need(alias in rows, 'not a Machine of this account')
    first = rows[scope]['policy']['places'][:2]
    need(rows[alias]['place'] not in first, 'the way back needs the first two Machines')
    added = {k for k, a in rows.items() if a['place'] not in first}
    need(seats.keys() == added and PAIR + sum(seats.values()) == rows[scope]['policy']['limits']['sessions_at_once'],
         'seats of the added Machines')
    place = c['accounts'].pop(alias)['place']
    rows = shared_rows(c, scope)
    for row in rows.values():
        row['policy']['places'].remove(place)
    seats_changed(rows, scope, -seats[alias])
    left = [a for a in [c['account'], *c['accounts'].values()] if a['place']['machine'] == place['machine']]
    if not any(a.get('one_sign_in') and a['provider'] != 'codex' for a in left):
        c['shared_provider_machines'].remove(place['machine'])
    if not left:
        del c['floors'][place['machine']]
    return c


def back(actual, before, scope, alias, machines, target, digest, floor):
    """Restore the native settings on the FIXED service. No key or vault operations.

    Waking a native session under the shared manifest updates its registration.
    Retain the kind only, never the grant, paths, active pack or extra places.
    Refuse drift instead of overwriting unrelated settings with an old snapshot.
    Take away every Machine that was added later first.
    """
    expected = switch(before, scope, alias, machines, target, digest, floor)
    need(actual == expected, 'service settings changed since Google activation')
    result = copy.deepcopy(before)
    result['provider_kinds'][digest] = 'antigravity'
    return result
