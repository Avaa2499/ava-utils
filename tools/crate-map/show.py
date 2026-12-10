import re, sys
crates={}; t=None
for l in open(sys.argv[1]):
    m=re.match(r'## Tier (\d+)',l)
    if m: t=int(m[1]); continue
    m=re.match(r'- \*\*([a-z0-9-]+)\*\*: (.*)',l)
    if m:
        p=m[2].split(' ← ')
        crates[m[1]]=(t,p[0].strip(),[x.strip() for x in p[1].split(',')] if len(p)>1 else [])
for n in sys.argv[2:]:
    if n not in crates: print(f"{n}: not in docs/crate-list.md"); continue
    t,d,u=crates[n]
    by=[k for k,v in crates.items() if n in v[2]]
    print(f"{n} (tier {t}): {d}\n  uses: {', '.join(u) or 'nothing'}\n  used by: {', '.join(by) or 'nothing'}")
