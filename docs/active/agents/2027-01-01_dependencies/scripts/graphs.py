"""The build graphs as cargo prints them (`cargo tree --prefix depth --no-dedupe`, x86_64 Linux): the parent of a line of
depth d is the last line of depth d-1, so each line is an edge. Three graphs, made by set.sh:
  tree_tui_depth.txt  -p ploke-tui, normal and build edges: the program and what builds it
  tree_ws_depth.txt   --workspace, normal and build edges: every member without tests
  tree_wsd_depth.txt  --workspace, with dev edges: tests and tools
Unlike `cargo metadata`, `cargo tree -p` resolves the features of the selected packages only, as a build of the program does.
"""
import collections, re, os
D = os.environ.get('DEPS_DATA', os.path.dirname(os.path.abspath(__file__)))
LINE = re.compile(r'^(\d+)(\S+) v(\S+)')

def read(name):
    g = collections.defaultdict(set); nodes = set(); stack = []
    for l in open(os.path.join(D, name)):
        m = LINE.match(l)
        if not m: continue
        d = int(m.group(1)); key = (m.group(2), m.group(3)); nodes.add(key)
        del stack[d:]
        if d > 0 and len(stack) == d: g[stack[d - 1]].add(key)
        stack.append(key)
    return {k: sorted(v) for k, v in g.items()}, nodes

def reach(g, roots, skip=frozenset()):
    seen = set(); q = collections.deque(r for r in roots if r not in skip); seen.update(q)
    while q:
        u = q.popleft()
        for v in g.get(u, ()):
            if v not in seen and v not in skip: seen.add(v); q.append(v)
    return seen

def shortest(g, roots):
    """BFS from several roots: {node: (distance, chain of keys from the root)}."""
    dist = {r: (0, [r]) for r in roots}; q = collections.deque(roots)
    while q:
        u = q.popleft()
        for v in g.get(u, ()):
            if v not in dist: dist[v] = (dist[u][0] + 1, dist[u][1] + [v]); q.append(v)
    return dist
