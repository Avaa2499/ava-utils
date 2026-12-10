import re, json, sys
src, tpl, out = sys.argv[1:4]
crates=[]; t=None
for l in open(src):
    m=re.match(r'## Tier (\d+)',l)
    if m: t=int(m[1]); continue
    m=re.match(r'- \*\*([a-z0-9-]+)\*\*: (.*)',l)
    if m:
        parts=m[2].split(' ← ')
        crates.append({"n":m[1],"t":t,"d":parts[0].strip(),"u":[x.strip() for x in parts[1].split(',')] if len(parts)>1 else []})
html=open(tpl).read().replace('/*DATA*/[]', json.dumps(crates, separators=(',',':')))
open(out,'w').write(html)
print(len(crates))
