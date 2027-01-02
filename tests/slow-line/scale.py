#!/usr/bin/env python3
"""scale.py TEMPLATE_ROOT NEW_ROOT SESSIONS [ACTIVE]: clone finished sessions of a real ledger (service stopped).
Every clone gets its own ids; numbers and references move by a fixed step."""
import sqlite3,sys,shutil,time,json
src,dst,want=sys.argv[1],sys.argv[2],int(sys.argv[3])
kept=int(sys.argv[4]) if len(sys.argv)>4 else 256
shutil.copytree(src,dst,ignore=lambda d,n:[x for x in n if x.endswith(".sock") or x.startswith("ledger-")])
for n in ("settings.json","machine"):
    p=f"{dst}/{n}"; s=open(p).read().replace(src,dst); open(p,"w").write(s)
c=sqlite3.connect(f"{dst}/ledger/ledger.sqlite",isolation_level=None)
c.execute("pragma journal_mode=OFF"); c.execute("pragma synchronous=OFF"); c.execute("pragma foreign_keys=OFF"); c.execute("pragma cache_size=-400000")
ids=[r[0] for r in c.execute("select session from service_sessions order by session")]
T=len(ids)
attempts=[r[0] for r in c.execute("select attempt_id from attempts")]
logs=c.execute("select max(receipt) from log").fetchone()[0]; dels=c.execute("select max(id) from deliveries").fetchone()[0]
nums=c.execute("select max(number) from attempts").fetchone()[0]; ords=c.execute("select max(ordinal) from transcript_streams").fetchone()[0]
now=int(time.time()*1000)
def conv(v,g):
    b=isinstance(v,bytes); s=v.decode() if b else v
    if not isinstance(s,str): return v
    if "-" in s or len(s)>=64:
        for i in range(T): 
            new=f"{g*T+i:07d}"; old=f"{i:07d}"
            s=s.replace("n-t"+old,"n-t"+new).replace("c-"+old,"c-"+new).replace("p-"+old+"-","p-"+new+"-")
        # attempt ids are hashes: keep them unique by their first eight signs
        if len(s)>=64: s=rx.sub(lambda m: f"{int(m[0][:8],16)^(g*2654435761&0xffffffff):08x}"+m[0][8:],s)
    return s.encode() if b else s
import re; rx=re.compile("|".join(attempts))
SKIP={"home","backup_history","snapshots","native_logins","service_identity","service_routes","service_skill_dataset"}
tables=[]
for (n,) in c.execute("select name from sqlite_master where type='table' and name not like 'sqlite_%'").fetchall():
    if n in SKIP: continue
    rows=c.execute(f'select * from "{n}"').fetchall()
    if rows: tables.append((n,[r[1] for r in c.execute(f'pragma table_info("{n}")')],rows))
STEP={"log":{"receipt":logs},"deliveries":{"id":dels,"origin":logs,"consumed":logs},"effects":{"receipt":logs,"item":dels},"attempts":{"number":nums,"item":dels},"transcript_streams":{"ordinal":ords}}
print("tables",[(n,len(r)) for n,_,r in tables],flush=True)
G=want//T; begin=time.time(); base=json.loads(c.execute("select state from snapshots where scope='fixture'").fetchone()[0]); extra={}
for g in range(1,G):
    c.execute("begin")
    age=(G-g)*T*int(365*86400000/want)
    for n,cols,rows in tables:
        step=STEP.get(n,{}); out=[]
        for r in rows:
            o=[]
            for k,v in zip(cols,r):
                if k in step: v=None if v is None else v+g*step[k]
                elif k in("created","changed") and isinstance(v,int): v=v-age
                else: v=conv(v,g)
                o.append(v)
            if o!=list(r): out.append(o) # else a row of the whole service, not of a session
        c.executemany(f'insert into "{n}" values({",".join("?"*len(cols))})',out)
    if (G-g)*T<=kept:
        for k,v in base["sessions"].items(): extra.update(json.loads(conv(json.dumps({k:v}),g)))
    c.execute("commit")
    if g%50==0: print(g,"of",G,round(time.time()-begin),"s",flush=True)
base["sessions"].update(extra); c.execute("update snapshots set state=? where scope='fixture'",(json.dumps(base,separators=(",",":")).encode(),))
print("check",c.execute("pragma foreign_key_check").fetchmany(3),c.execute("select count(*) from service_sessions").fetchone(),flush=True)
c.close()
open(f"{dst}/made-at","w").write(dst)
