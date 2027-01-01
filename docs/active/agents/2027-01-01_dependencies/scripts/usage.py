"""What ploke needs each outside package for: the shortest way from a member of the workspace (BFS over the graph of
cargo metadata, x86_64 Linux, without tests and without `ploke-eval`), the member that reaches it, the direct
dependencies of every member, and how often the code of the workspace names the package.

Writes usage.json. Text counts only for the last part: a grep for `name::` and `use name` in crates/, proc_macros/ and xtask/.
"""
import json, os, re, collections
D = os.environ.get('DEPS_DATA', os.path.dirname(os.path.abspath(__file__)))
ROOT = os.environ.get('PLOKE_ROOT', os.path.abspath(os.path.join(D, '..', '..')))
meta = json.load(open(os.path.join(D, 'meta.json')))
members = set(meta['workspace_members'])
pk = {p['id']: p for p in meta['packages']}
outside = {pid: p for pid, p in pk.items() if pid not in members}

# the build graphs as cargo prints them (graphs.py): the program, the workspace without tests, with tests
import graphs
gt, nt = graphs.read('tree_tui_depth.txt')
gw, nw = graphs.read('tree_ws_depth.txt')
gd, nd = graphs.read('tree_wsd_depth.txt')
mkeys = {k for k in nw if k[0] in {pk[m]['name'] for m in members}}
tui = [k for k in nt if k[0] == 'ploke-tui']
dist_t = graphs.shortest(gt, tui)
dist_w = graphs.shortest(gw, mkeys)
dist_d = graphs.shortest(gd, mkeys)
key_of = {pid: (p['name'], p['version']) for pid, p in outside.items()}

lib_name = {}
for pid, p in pk.items():
    for t in p['targets']:
        if 'lib' in t['kind'] or 'proc-macro' in t['kind']:
            lib_name[pid] = t['name'].replace('-', '_')

# direct dependencies of each member, by kind (from the resolve graph, so several versions of one name are told apart)
direct = collections.defaultdict(list)
reqs = {m: {d['name']: d for d in pk[m]['dependencies']} for m in members}
for n in meta['resolve']['nodes']:
    if n['id'] not in members: continue
    for d in n['deps']:
        kinds = sorted({(k['kind'] or 'normal') for k in d['dep_kinds']})
        r = reqs[n['id']].get(d['name'], {})
        direct[n['id']].append({'name': d['name'], 'kinds': kinds, 'req': r.get('req'), 'optional': r.get('optional'), 'id': d['pkg']})

# text count in the code of the workspace: lines that name the library
src_dirs = ['crates', 'proc_macros', 'xtask']
code = {}
for sd in src_dirs:
    for r, ds, fs in os.walk(os.path.join(ROOT, sd)):
        ds[:] = [x for x in ds if x not in ('target', 'node_modules', '.git')]
        for f in fs:
            if f.endswith('.rs'):
                code[os.path.join(r, f)] = open(os.path.join(r, f), errors='replace').read()
def member_of(path):
    rel = os.path.relpath(path, ROOT).split(os.sep)
    return '/'.join(rel[:2]) if rel[0] in ('crates', 'proc_macros') else rel[0]

# one pass over the code: for each file, the number of lines that name each library
REF = re.compile(r'\b([A-Za-z_][A-Za-z0-9_]*)\s*(?:::|\s*::\s*\{)|\buse\s+([A-Za-z_][A-Za-z0-9_]*)\b|\bextern\s+crate\s+([A-Za-z_][A-Za-z0-9_]*)\b')
per_file = {}
for f, t in code.items():
    c = collections.Counter()
    for l in t.splitlines():
        seen = set()
        for m in REF.finditer(l):
            n = m.group(1) or m.group(2) or m.group(3)
            if n not in seen: seen.add(n); c[n] += 1
    per_file[f] = c
libs = collections.defaultdict(list)
for pid, p in outside.items():
    libs[lib_name.get(pid, p['name'].replace('-', '_'))].append(pid)

usage = {}
for pid, p in outside.items():
    name = p['name']; lib = lib_name.get(pid, name.replace('-', '_'))
    shared = len(libs[lib]) > 1
    files = {}; lines = 0
    for f, c in per_file.items():
        if c.get(lib):
            files[member_of(f)] = files.get(member_of(f), 0) + c[lib]; lines += c[lib]
    k = key_of[pid]
    chain = [' '.join(x) for x in dist_t[k][1]] if k in dist_t else None
    chain_w = [' '.join(x) for x in dist_w[k][1]] if k in dist_w else None
    chain_dev = [' '.join(x) for x in dist_d[k][1]] if k in dist_d else None
    chain_tui = [x[0] for x in dist_t[k][1]] if k in dist_t else None
    direct_of = sorted({(pk[m]['name'], kd) for m in members for x in direct[m] if x['id'] == pid for kd in x['kinds']})
    usage[pid] = {
        'shortest': len(chain) - 1 if chain else None, 'chain': chain,
        'chain_ws': chain_w, 'chain_dev': chain_dev,
        'shortest_tui': len(chain_tui) - 1 if chain_tui else None, 'chain_tui': chain_tui,
        'direct_of': direct_of, 'lines_in_workspace': lines, 'lines_by_member': files,
        'same_lib_name_in_lock': sorted(libs[lib]),
        'only_via_eval': False, 'dev_only': (k not in nw) and (k in nd),
    }
json.dump({'usage': usage, 'direct': {pk[m]['name']: direct[m] for m in members}}, open(os.path.join(D, 'usage.json'), 'w'), indent=0, sort_keys=True)
c = collections.Counter((u['shortest'] is not None, u['only_via_eval'], u['dev_only']) for u in usage.values())
print(len(usage), 'outside packages on x86_64; in the program:', len(dist_t) - 1, 'reached without tests:', len(dist_w) - len(mkeys),
      'only via tests:', sum(1 for u in usage.values() if u['dev_only']))
print('depth counts:', sorted(collections.Counter(u['shortest'] for u in usage.values() if u['shortest'] is not None).items()))
