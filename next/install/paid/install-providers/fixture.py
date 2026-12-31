"""Synthetic service input for offline staging tests."""
import uuid

ids = ['codex-deepseek','deepseek-harness','matrix-pi-openai']


def options(provider):
    return dict(machine='paid-'+provider, cwd='/projects/'+provider, generation='worker-2',
                exit_id='paid-exit', network='paid-network')


def initial():
    place = dict(machine='primary', exit='original', network='original')
    first = dict(provider_account_id=str(uuid.uuid4()), policy=dict(places=[place]),
                 provider='codex',plugin={},place=place,cwd='/original',generation='worker-1')
    cfg = dict(scope='primary',account=first,plugins=[],provider_kinds={},
               machines={'primary':'a'*64}, projects=[dict(name='original',machine='primary',source_path='/original')])
    for n, provider in enumerate(ids):
        route = options(provider)
        cfg['machines'][route['machine']] = str(n)*64
        cfg['projects'].append(dict(name=provider,machine=route['machine'],source_path=route['cwd']))
    return cfg
