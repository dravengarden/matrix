from pathlib import Path
from config import add
from fixture import initial, options
import tempfile,uuid,sys,shutil,subprocess
root=Path.cwd()
with tempfile.TemporaryDirectory() as d:
    d=Path(d); share=d/'share';share.mkdir()
    providers=['codex-deepseek','deepseek-harness']
    (share/'session').mkdir()
    for i in providers+['grok','codex','antigravity','matrix-pi-openai','matrix-pi-anthropic']:
        folder=share/('provider' if i=='codex' else 'provider-'+i)
        folder.mkdir()
        shutil.copyfile(root/'next/plugins'/i/'manifest.json',folder/'manifest.json')
    (share/'digests').write_bytes(subprocess.check_output([sys.executable,'next/install/digests.py',share]))
    cfg=initial()
    for i in providers:
        cfg=add(cfg,root,share,Path(sys.argv[1])/i/'active/content',d,i,i,str(uuid.uuid4()),d/'signer',**options(i))
        a=cfg['accounts'][i]
        if len(sys.argv)>2:subprocess.run([sys.argv[2],a["provider_policy"],a["provider_directory"]],check=True)
        print(i,a['provider_version'],a['provider_generation_digest'][:18])
    from runpy import run_path
    pi=run_path(str(Path(__file__).resolve().parents[1]/"install-pi/config.py"))
    provider="matrix-pi-openai"
    cfg=pi["add"](cfg,root,share,Path(sys.argv[1])/provider/"active/content",d,provider,"pi",str(uuid.uuid4()),d/"signer",**options(provider))
    for row in cfg["accounts"].values():
        for policy in (row["plugin"],row["policy"]):
            assert policy["limits"]["sessions_at_once"]==policy["limits"]["turns_at_once"]==1
    assert len(cfg['accounts'])==len(cfg['plugins'])==len(cfg['provider_kinds'])==3
