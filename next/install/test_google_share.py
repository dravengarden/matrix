"""Offline only. The signing package and real Machines are checked separately in a VM."""
import copy
import json
from pathlib import Path
import tempfile
import unittest

import google_share as share


class Sharing(unittest.TestCase):
    def test_native_budget(self):
        out = share.native(self.cfg, 'main', 'near')
        for layer in ('policy','plugin'):
            self.assertEqual(out['accounts']['main'][layer]['limits'],
                             dict(sessions_at_once=6, turns_at_once=6, starts_per_hour=1000, sessions_kept=200))
        self.assertEqual(out['account'], self.cfg['account'])
        self.assertNotIn('one_sign_in', out['accounts']['main'])
        with self.assertRaises(ValueError):
            share.native(self.cfg, 'main', 'far')
        with self.assertRaises(ValueError):
            share.native(out, 'main', 'near')

    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.floor = self.root / 'floor'
        self.floor.write_bytes(b'test')
        x, y = ({'machine': name, 'network': name, 'exit': name} for name in ['near', 'far'])
        limits = dict(sessions_at_once=2, turns_at_once=2, starts_per_hour=1000, sessions_kept=200)
        google = dict(provider='antigravity', generation='worker', place=x, provider_account_id='same',
                      policy=dict(places=[x], limits=limits), plugin=dict(limits=limits), cwd='here')
        self.cfg = dict(
            scope='primary', machines={'near': '', 'far': '', 'browser': ''},
            account_vault='vault', floors={'near': {}},
            account=dict(provider='codex', one_sign_in='primary', place=x, service_signer='signer'),
            accounts=dict(main=google, other=dict(provider='codex', one_sign_in='primary',
                                                   place=y, generation='worker', cwd='there')),
            plugins=[dict(digest='old', effects=dict(start_worker='lookup', login='never_repeat'))],
            provider_kinds={'old': 'antigravity'})

    def change(self, alias='second', machines=('near', 'far')):
        return share.switch(self.cfg, 'main', alias, machines, self.root, 'new', self.floor)

    def test_one_account_and_budget(self):
        before = copy.deepcopy(self.cfg)
        cfg = self.change()
        self.assertEqual(before, self.cfg)
        self.assertEqual(cfg['shared_provider_machines'], ['near', 'far'])
        self.assertEqual(cfg['provider_kinds'], {'old': 'antigravity', 'new': 'antigravity'})
        a, b = (cfg['accounts'][name] for name in ('main', 'second'))
        self.assertEqual(a['policy']['places'], [a['place'], b['place']])
        self.assertEqual(a['one_sign_in'], 'main')
        self.assertEqual(b, {**a, 'place': self.cfg['accounts']['other']['place'], 'cwd': 'there'})
        for source in ('policy', 'plugin'):
            self.assertEqual(a[source]['limits'], dict(sessions_at_once=8, turns_at_once=8,
                                                       starts_per_hour=1000, sessions_kept=200))

    def test_settings_only_return_keeps_recognition_without_shared_rights(self):
        shared = self.change()
        args = ('main', 'second', ('near', 'far'), self.root, 'new', self.floor)
        back = share.back(shared, self.cfg, *args)
        self.assertEqual(back, {**self.cfg, 'provider_kinds': {'old': 'antigravity', 'new': 'antigravity'}})
        self.assertEqual(share.switch(back, *args), shared)
        shared['unrelated'] = True
        with self.assertRaises(ValueError):
            share.back(shared, self.cfg, *args)

    def add(self, cfg, alias='third', machine='head', seats=2, floor=None):
        place = dict(machine=machine, network='any-label', exit='192.0.2.10')
        return share.add(cfg, 'main', alias, place, '/empty', 'head-worker', floor or self.floor, seats)

    def test_a_machine_added_later_and_taken_away_again(self):
        self.cfg['machines'].update(head='', fourth='')
        two = self.change()
        three = self.add(two)
        self.assertEqual(three['shared_provider_machines'], ['near', 'far', 'head'])
        rows = [three['accounts'][k] for k in ('main', 'second', 'third')]
        for row in rows:
            self.assertEqual([p['machine'] for p in row['policy']['places']], ['near', 'far', 'head'])
            for layer in ('policy', 'plugin'):
                self.assertEqual(row[layer]['limits'], dict(sessions_at_once=10, turns_at_once=10,
                                                            starts_per_hour=1000, sessions_kept=200))
        self.assertEqual((rows[2]['cwd'], rows[2]['generation'], rows[2]['one_sign_in']), ('/empty', 'head-worker', 'main'))
        four = self.add(three, 'zfourth', 'fourth', 1)
        self.assertEqual(four['accounts']['main']['policy']['limits']['sessions_at_once'], 11)
        self.assertEqual(share.remove(four, 'main', 'zfourth', dict(third=2, zfourth=1)), three)
        # Any one of them can go, and the way back to the native sign-in is open again.
        self.assertEqual([p['machine'] for p in share.remove(four, 'main', 'third', dict(third=2, zfourth=1))['accounts']['main']['policy']['places']],
                         ['near', 'far', 'fourth'])
        self.assertEqual(share.remove(three, 'main', 'third', dict(third=2)), two)
        args = ('main', 'second', ('near', 'far'), self.root, 'new', self.floor)
        with self.assertRaises(ValueError):
            share.back(three, self.cfg, *args)
        share.back(share.remove(three, 'main', 'third', dict(third=2)), self.cfg, *args)

    def test_only_an_enrolled_machine_joins_once_and_only_a_shared_account(self):
        two = self.change()
        for cfg, change in [(two, dict(machine='head')), (two, dict(machine='far')), (two, dict(machine='browser', alias='second')),
                            (two, dict(machine='browser', alias='first')), (two, dict(machine='browser', seats=0)),
                            (self.cfg, dict(machine='browser'))]:
            with self.assertRaises(ValueError):
                self.add(cfg, **change)
        self.cfg['machines']['head'] = ''
        three = self.add(self.change())
        for alias in ('main', 'second'):
            with self.assertRaisesRegex(ValueError, 'way back needs'):
                share.remove(three, 'main', alias, dict(third=2))
        for alias, seats in (('other', 2), ('absent', 2), ('third', 6), ('third', 1)):
            with self.assertRaises(ValueError):
                share.remove(three, 'main', alias, dict(third=seats))

    def test_what_else_the_machine_serves_stays(self):
        two = self.change()
        # Another shared account there, and a floor that also admits another vendor.
        two['machines']['head'] = ''
        two['shared_provider_machines'].append('head')
        two['accounts']['key'] = dict(provider='grok', one_sign_in='key', place=dict(machine='head'))
        two['floors']['head'] = dict(path=str(self.floor), digest=share.sha(b'test').removeprefix('sha256:'), anthropic=True)
        three = self.add(two)
        self.assertTrue(three['floors']['head']['anthropic'])
        self.assertEqual(share.remove(three, 'main', 'third', dict(third=2)), two)
        other = self.root / 'other'
        other.write_bytes(b'another rule')
        with self.assertRaisesRegex(ValueError, 'another floor'):
            self.add(two, floor=other)

    def test_other_providers_may_be_shared_first(self):
        self.cfg['shared_provider_machines'] = ['far', 'elsewhere']
        shared = self.change()
        self.assertEqual(shared['shared_provider_machines'], ['far', 'elsewhere', 'near'])
        args = ('main', 'second', ('near', 'far'), self.root, 'new', self.floor)
        self.assertEqual(share.back(shared, self.cfg, *args)['shared_provider_machines'], ['far', 'elsewhere'])

    def test_wrong_scope_or_route(self):
        for alias in ['first', 'main', 'other', 'primary']:
            with self.assertRaises(ValueError):
                self.change(alias)
        with self.assertRaises(ValueError):
            self.change(machines=('near', 'browser'))
        self.cfg['accounts']['main']['plugin']['places'] = [{'machine': 'third'}]
        with self.assertRaises(ValueError):
            self.change()

    def test_only_the_signed_portable_method(self):
        twin = dict(id='google-account', executor='test', required_bundle_keys=['oauth_token'])
        auth = dict(schema_version=1, portable_schema='antigravity-auth-v1',
                    projection_schema='antigravity-home-v1', refresh='compare_and_swap',
                    methods=[twin, dict(twin, id='google-subscription', native_identity='account')])
        def pin(data):
            return share.sha(json.dumps(data, separators=(',', ':')).encode())
        contract = dict(authentication=auth, compatibility=dict(auth_contract_fingerprint=pin(auth)))
        self.assertEqual(share.portable(contract), pin(dict(auth, methods=[twin])))
        twin['executor'] = 'other'
        with self.assertRaisesRegex(ValueError, 'full fingerprint'):
            share.portable(contract)
        contract['compatibility']['auth_contract_fingerprint'] = pin(auth)
        with self.assertRaisesRegex(ValueError, 'Google methods'):
            share.portable(contract)


if __name__ == '__main__':
    unittest.main()
