"""Offline private staging. Never invokes a service or reads a signer."""
import argparse
import json
import os
import runpy
import uuid
from pathlib import Path

def stage():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('provider', choices=['codex-deepseek','deepseek-harness','claude-deepseek','matrix-pi-openai'])
    p.add_argument('scope')
    for arg in ('previous','source','share','content','out','signer','candidate'):
        p.add_argument(arg, type=Path)
    for arg in ('machine','cwd','generation','exit','network'):
        p.add_argument('--'+arg, required=True)
    a = p.parse_args()
    os.umask(0o077)
    if not all(v.is_absolute() for v in vars(a).values() if isinstance(v,Path)):
        p.error('use absolute paths')
    cfg = json.loads(a.previous.read_bytes())
    if cfg.get('pi_anthropic') or cfg.get('claude_handover') or a.candidate.exists():
        p.error('unexpected open configuration or existing candidate')
    pi = a.provider == 'matrix-pi-openai'
    if not __debug__:
        p.error('assertions required for package checks')
    if pi or a.provider == 'deepseek-harness':
        component = 'provider_adapter-matrix-pi' if pi else 'provider_cli-deepseek-harness'
        check = runpy.run_path(str(a.source / 'next/plugins/test_paid_runtime.py'))['check']
        check(a.provider, a.content / 'runtime' / component / 'content')
    kit = Path(__file__).resolve().parents[1]
    builder = kit / ('install-pi' if pi else 'install-providers') / 'config.py'
    account = str(uuid.uuid4())
    cfg = runpy.run_path(str(builder))['add'](cfg,a.source,a.share,a.content,a.out,
                                               a.provider,a.scope,account,a.signer,
                                               machine=a.machine,cwd=a.cwd,generation=a.generation,
                                               exit_id=a.exit,network=a.network)
    cfg.update(settings_providers=True,settings_login=True,session_login=True,
               settings_usage=True,settings_quota=True,session_options=True,
               access_modes=True,drafts=True)
    if pi:
        cfg['pi_openai'] = True
    with a.candidate.open('x') as f:
        json.dump(cfg,f)
    print(a.provider,a.scope,account)

if __name__ == '__main__':
    stage()
