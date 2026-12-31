"""Dry-run the offline coordinator tools with dummy grants and stale test inputs."""
from pathlib import Path
from fixture import initial, ids, options
import runpy
import tempfile,sys,shutil,subprocess,json,uuid
root=Path.cwd()
kit=Path(__file__).resolve().parent
with tempfile.TemporaryDirectory() as td:
    d=Path(td)
    share=d/'share'
    (share/'session').mkdir(parents=True)
    for i in ids+['grok','codex','antigravity','matrix-pi-anthropic']:
        folder=share/('provider' if i=='codex' else 'provider-'+i)
        folder.mkdir()
        shutil.copyfile(root/'next/plugins'/i/'manifest.json',folder/'manifest.json')
    (share/'digests').write_bytes(subprocess.check_output([sys.executable,'next/install/digests.py',share]))
    previous=d/'previous'
    cfg=initial()
    previous.write_text(json.dumps(cfg))
    def rejected(cmd,reason):
        bad=subprocess.run(cmd,capture_output=True)
        assert bad.returncode and reason in bad.stderr, bad.stderr
        assert not Path(cmd[11]).exists() and not (d/cmd[4]).exists()

    for i in ['grok',*ids]:
        content=Path(sys.argv[1])/i/'active/content'
        candidate=d/(i+'.json')
        cmd=[sys.executable,'-B',kit/'stage.py',i,i,previous,root,share,content,d,d/'signer',candidate]
        args=options(i)
        flags=['--machine',args['machine'],'--cwd',args['cwd'],'--generation',args['generation'],
               '--exit',args['exit_id'],'--network',args['network']]
        if i=='grok':
            cmd[8]=Path(sys.argv[2])/i/'active/content'
            rejected(cmd+flags,b'invalid choice')
            try:
                runpy.run_path(str(kit/'config.py'))['add'](cfg,root,share,cmd[8],d,i,i,str(uuid.uuid4()),d/'signer',**args)
            except ValueError as err:
                assert str(err)=='provider configuration mismatch'
            else:
                raise AssertionError('direct Grok configuration accepted')
            continue
        rejected(cmd,b'required')
        cmd+=flags
        bad=subprocess.run(cmd,capture_output=True)
        assert bad.returncode and not candidate.exists(),bad.stdout
        if i=='codex-deepseek':
            assert b'requires a new signed build' in bad.stderr,bad.stderr
        else:
            assert b'AssertionError' in bad.stderr,bad.stderr
        cmd[8]=Path(sys.argv[2])/i/'active/content'
        if i=='codex-deepseek':
            target=d/('wrong-'+i)
            target.mkdir()
            for file in cmd[8].iterdir():
                if file.is_file():shutil.copyfile(file,target/file.name)
            shutil.copyfile(content/'package.cowboy-plugin',target/'package.cowboy-plugin')
            mismatch=subprocess.run([*cmd[:8],target,*cmd[9:]],capture_output=True)
            assert mismatch.returncode and b'configuration mismatch' in mismatch.stderr
            assert not candidate.exists()
        for other in [cfg['account'],*cfg.get('accounts',{}).values()]:
            wrong=cmd.copy()
            wrong[13]=other['place']['machine']
            wrong[15]=other['cwd']
            rejected(wrong,b'Machine already assigned')
        first=cfg['account']
        first['policy']['places'].append(dict(machine=args['machine'],exit='other',network='other'))
        previous.write_text(json.dumps(cfg))
        rejected(cmd,b'Machine allowed by another account')
        first['policy']['places'].pop()
        previous.write_text(json.dumps(cfg))
        subprocess.run(cmd,check=True)
        cfg=json.loads(candidate.read_bytes())
        assert cfg['drafts'] and cfg['access_modes'] and cfg['accounts'][i]['admitted']
        account=cfg['accounts'][i]
        place=dict(machine=args['machine'],exit=args['exit_id'],network=args['network'])
        assert account['place']==place and account['policy']['places']==[place]
        assert account['cwd']==args['cwd'] and account['generation']==args['generation']
        roots=runpy.run_path(str(root/'next/install/workspaces.py'))['document'](cfg,args['machine'])
        assert len(roots['workspaces'])==1
        assert roots['workspaces'][0].split('=',1)[1]==args['cwd']
        assert candidate.stat().st_mode&0o777==0o600
        previous=candidate
    assert len(cfg['accounts'])==3 and cfg['pi_openai']
