"""Make the crates.io cache of cargo-vet (crates-io-cache.json) from the files that cratesio.py fetched politely, so that
cargo-vet does not ask crates.io itself (it opens up to 40 connections at once).

    python3 vet_cache.py            # writes vet-cache/crates-io-cache.json
"""
import json, os, glob
D = os.environ.get('DEPS_DATA', os.path.dirname(os.path.abspath(__file__)))
cache = {'version': 2, 'users': {}, 'crates': {}}
n = 0
for f in glob.glob(os.path.join(D, 'cratesio', '*', 'crate.json')):
    d = json.load(open(f))
    if 'versions' not in d: continue
    name = os.path.basename(os.path.dirname(f)); versions = {}
    for v in d['versions']:
        src = None
        if v.get('published_by'):
            u = v['published_by']; cache['users'][str(u['id'])] = {'login': u['login'], 'name': u.get('name')}
            src = {'user-id': u['id']}
        elif v.get('trustpub_data'):
            tp = v['trustpub_data']
            if tp.get('provider') == 'github': src = {'trusted-publisher': 'github:' + tp['repository']}
        versions[v['num']] = {'created_at': v['created_at'], 'source': src}
    cache['crates'][name] = {'versions': versions, 'metadata': {'description': d['crate'].get('description'), 'repository': d['crate'].get('repository')}}
    n += 1
os.makedirs(os.path.join(D, 'vet-cache'), exist_ok=True)
json.dump(cache, open(os.path.join(D, 'vet-cache', 'crates-io-cache.json'), 'w'))
print(n, 'crates in the cache;', len(cache['users']), 'users')
