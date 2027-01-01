"""Compare the answer of vet.py with the answer of cargo-vet 0.10.5 itself (vet-run.json: default policy, safe-to-deploy
asked; vet-run-safe-to-run.json: a policy that asks safe-to-run only). In both files a package that is not in `failures`
has the criterion. Prints the differences; a difference is a fault of vet.py unless the package is not on crates.io.

cargo vet asks safe-to-deploy only of what a build of the members pulls in (normal and build edges), and safe-to-run of what
only tests and tools pull in (dev edges, resolver.rs `resolve_requirements`); vet.py answers both questions for every package,
so the comparison asks it the one that applies.
"""
import json, os, sys
D = os.environ.get('DEPS_DATA', os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, D)
import graphs
def passed(name):
    """{package: the criteria that cargo vet reports missing}; absent = certified for everything asked."""
    p = os.path.join(D, name)
    if not os.path.exists(p): return None
    d = json.load(open(p))
    return {' '.join((x['name'], x['version'])): set(x['missing_criteria']) for x in d.get('failures', [])}
a = json.load(open(os.path.join(D, 'audits.json')))
s = json.load(open(os.path.join(D, 'set.json')))
g = json.load(open(os.path.join(D, 'vet-graph.json')))     # `cargo vet dump-graph --output-format json`
# cargo vet asks safe-to-deploy of the roots (members that nothing else builds on) and of what their normal and build
# edges reach on any target, and safe-to-run of what only dev edges reach (resolver.rs `resolve_requirements`).
nb = {i: p['normal_and_build_deps'] for i, p in enumerate(g)}
roots = [i for i, p in enumerate(g) if p['is_root']]
reach = graphs.reach(nb, roots)
deploy_set = {(g[i]['name'], g[i]['version']) for i in reach}
print('nodes', len(g), 'roots', len(roots), '; reached by normal or build edges:', len(deploy_set))
f1 = passed('vet-run.json'); f2 = passed('vet-run-safe-to-run.json')
if f1 is None:
    print('cargo vet was not run'); sys.exit()
diff = []
for key, r in a.items():
    if not s[key]['source'].startswith('registry+'): continue     # cargo vet treats a git package as first-party
    key_t = tuple(key.split(' ', 1))
    if key_t in deploy_set: mine_d, mine_r = bool(r['deploy']), bool(r['deploy'] or r['run_only'])
    else: mine_d, mine_r = True, bool(r['deploy'] or r['run_only'])     # dev-only: safe-to-run is all that is asked
    vet_d = 'safe-to-deploy' not in f1.get(key, ())
    vet_r = ('safe-to-run' not in f2.get(key, ())) if f2 is not None else None
    if mine_d != vet_d or (vet_r is not None and mine_r != vet_r):
        diff.append((key, 'mine deploy=%s vet=%s' % (mine_d, vet_d), 'mine run=%s vet=%s' % (mine_r, vet_r)))
print(len(a), 'packages;', len(diff), 'differences between vet.py and cargo vet')
for x in diff[:60]: print('  ', *x)
reg = [k for k in a if s[k]['source'].startswith('registry+')]
print('cargo vet: safe-to-deploy', sum(1 for k in reg if 'safe-to-deploy' not in f1.get(k, ())), '; safe-to-run', sum(1 for k in reg if f2 is not None and 'safe-to-run' not in f2.get(k, ())), '; of', len(reg), 'packages of crates.io')
