"""Which outside packages does the workspace need, and in which group.

Reads the files that `set.sh` made with cargo metadata and cargo tree (--locked, --offline).
Writes set.json: for each outside package (name, version): group, kinds (proc-macro, build script, C/C++/asm files), source.
"""
import json, os, re, sys, collections
D = os.environ.get('DEPS_DATA', os.path.dirname(os.path.abspath(__file__)))

def tree(name):
    out = set()
    for l in open(os.path.join(D, name)):
        m = re.match(r'^(\S+) v(\S+)', l)
        if m and '(' not in l.split(' v')[0]:
            out.add((m[1], m[2]))
    return out

meta = json.load(open(os.path.join(D, 'meta_all.json')))
metax = json.load(open(os.path.join(D, 'meta.json')))
members = set(meta['workspace_members'])
pk = {p['id']: p for p in meta['packages']}
outside = {p['id']: p for p in meta['packages'] if p['id'] not in members}
x86 = {p['id'] for p in metax['packages'] if p['id'] not in members}

tui_normal = tree('tree_tui_normal.txt')
tui_nb = tree('tree_tui_nb.txt')
ws_nb = tree('tree_ws_nb.txt')
ws_nbd = tree('tree_ws_nbd.txt')
all_t = tree('tree_all.txt')
eval_nb = tree('tree_eval_nb.txt')
noeval_nb = tree('tree_ws_noeval_nb.txt')
noeval_nbd = tree('tree_ws_noeval_nbd.txt')
all_noeval = tree('tree_all_noeval.txt')

def kinds(p):
    k = set()
    for t in p['targets']:
        for kd in t['kind']:
            if kd == 'proc-macro': k.add('macro')
            if kd == 'custom-build': k.add('build-script')
    return k

rows = {}
for pid, p in outside.items():
    key = (p['name'], p['version'])
    k = kinds(p)
    if key in tui_normal and 'macro' not in k:
        g = 'program'
    elif key in tui_nb:
        g = 'build'  # build scripts, macros, build dependencies of the program
    elif key in eval_nb and key not in noeval_nb and key not in noeval_nbd:
        g = 'eval'
    elif key in ws_nb or key in noeval_nb:
        g = 'tool'
    elif key in ws_nbd or key in noeval_nbd:
        g = 'test'
    elif key in all_noeval:
        g = 'other-system'
    elif key in all_t:
        g = 'eval'
    else:
        g = 'unreached'
    src = p['source'] or 'path'
    rows[key] = {'group': g, 'kinds': sorted(k), 'source': src, 'id': pid,
                 'in_tui_normal': key in tui_normal, 'in_tui_nb': key in tui_nb, 'x86': pid in x86,
                 'repository': p.get('repository'), 'manifest_path': p['manifest_path']}

c = collections.Counter(r['group'] for r in rows.values())
print(len(rows), 'outside packages', dict(c))
print('x86_64 graph:', len(x86))
print('in ploke-tui normal:', len(tui_normal), 'normal+build:', len(tui_nb))
print('unreached:', sorted(k for k, r in rows.items() if r['group'] == 'unreached'))
print('other-system:', sorted(k for k, r in rows.items() if r['group'] == 'other-system'))
json.dump({' '.join(k): v for k, v in rows.items()}, open(os.path.join(D, 'set.json'), 'w'), indent=0)
