"""What each direct dependency costs: the packages that are there only for it, and their `unsafe` (by rustc).

For a direct dependency D of a member: reach(D) in the build graph, minus everything the other roots reach without passing
through D. Those packages go away if D goes. Two graphs (graphs.py): the program (`-p ploke-tui`) and the whole workspace
without tests. Writes exclusive.json: {D: {'only': [...], 'count', 'unsafe', 'unsafe_packages'}} for the workspace, and
exclusive_ploke-tui.json for the program.
"""
import json, os, collections, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import graphs
D = os.environ.get('DEPS_DATA', os.path.dirname(os.path.abspath(__file__)))
meta = json.load(open(os.path.join(D, 'meta.json')))
members = {p['name'] for p in meta['packages'] if p['id'] in set(meta['workspace_members'])}
pk = {p['id']: p for p in meta['packages']}
rustc = json.load(open(os.path.join(D, 'unsafe_rustc.json')))['packages']
unsafe = {(pk[i]['name'], pk[i]['version']): r['total'] for i, r in rustc.items()}

def run(graph_file, root):
    g, nodes = graphs.read(graph_file)
    mkeys = [k for k in nodes if k[0] in members]
    roots = [k for k in mkeys if k[0] == root] if root else mkeys
    inner = graphs.reach(g, roots)
    direct = collections.defaultdict(set)
    for m in inner:
        for v in g.get(m, ()):
            if v[0] not in members: direct[v].add(m[0])
    allpk = graphs.reach(g, roots)
    out = {}
    for d, ms in direct.items():
        gone = {x for x in allpk - graphs.reach(g, roots, frozenset({d})) if x[0] not in members and x != d}
        out[' '.join(d)] = {'direct_of': sorted(ms), 'of_member': any(m in members for m in ms), 'only': sorted(' '.join(x) for x in gone), 'count': len(gone) + 1,
                            'unsafe': sum(unsafe.get(x, 0) for x in gone) + unsafe.get(d, 0),
                            'unsafe_packages': sum(1 for x in gone if x in unsafe) + (1 if d in unsafe else 0)}
    return out

if __name__ == '__main__':
    for graph_file, root, name in (('tree_ws_depth.txt', None, 'exclusive.json'), ('tree_tui_depth.txt', 'ploke-tui', 'exclusive_ploke-tui.json')):
        out = run(graph_file, root)
        json.dump(out, open(os.path.join(D, name), 'w'), indent=0, sort_keys=True)
        print('==', name, len(out), 'direct dependencies')
        for d, v in sorted(out.items(), key=lambda kv: -kv[1]['count']):
            if v['count'] >= 3 and v['of_member']: print(f"   {d}: {v['count']} packages ({v['unsafe_packages']} with unsafe, {v['unsafe']} hits) by {', '.join(v['direct_of'])}")
