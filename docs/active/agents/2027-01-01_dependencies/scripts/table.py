"""Join everything into packages.tsv: one row for each outside package and version of the lock file.

Inputs (made by the other scripts in this folder): set.json, usage.json, unsafe_rustc.json, unsafe_text.json, audits.json,
rustsec.json, vcs.json, exclusive*.json, cratesio/<name>/{crate,owners,revdep}.json, proposals.json (by hand).
Columns: see HEAD. Counts by rustc are what the build of this computer compiles (x86_64 Linux, all targets of the
workspace); counts by text are the upper bound over every file of the package.

The proposal for each package with `unsafe`, C or assembly files, a build script or a macro follows a rule, unless
proposals.json names the package (by hand):
  0. The version is yanked on crates.io and no advisory hits it: update first; then trust only if the next version is reviewed.
  1. An advisory of RustSec that is a vulnerability or unsound hits the version: update first when a compatible fixed
     version exists (same major, or same minor for 0.x); then trust only if that version is reviewed (a delta audit that
     starts at a version nobody audited in full certifies nothing), else the owner has to look.
  2. An unmaintained advisory hits the version: the owner has to look (the registry has no fixed version for that).
  3. A review (full audit or a chain of deltas) of the exact version gives the criterion that applies, safe-to-deploy for
     what a build pulls in, safe-to-run for what only tests and tools pull in: trust.
  4. Only a wildcard entry gives it, or the version is reviewed for safe-to-run but a build pulls it in: the owner has to
     look, with the signals.
  5. Nothing: the owner has to look, with the signals (downloads, dependents, who published, tag).

What applies to a package (`vet_asked`) is what cargo vet asks of it (vet-graph.json, its own graph; resolver.rs
`resolve_requirements`): safe-to-deploy when a root member reaches it over a normal or build edge on any target,
safe-to-run when only dev edges reach it.
"""
import json, os, csv, collections, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import vet
D = os.environ.get('DEPS_DATA', os.path.dirname(os.path.abspath(__file__)))
ROOT = os.environ.get('PLOKE_ROOT', os.path.abspath(os.path.join(D, '..', '..')))
OUT = os.path.join(ROOT, 'docs', 'active', 'agents', '2027-01-01_dependencies')
HEAD = ['name', 'version', 'group', 'kind', 'through', 'direct_of', 'lines_in_code', 'redundant', 'unsafe_rustc', 'unsafe_kinds', 'unsafe_text',
        'extern_blocks', 'native_files', 'vet_asked', 'vet_safe_to_deploy', 'vet_safe_to_run_only', 'ub_risk', 'wildcard', 'trusted_hint', 'violation',
        'rustsec_hit', 'rustsec_other', 'fixed_compatible', 'downloads', 'recent_downloads', 'last_release', 'dependents', 'owners', 'publisher',
        'yanked', 'tag', 'proposal', 'reason']

def load(name):
    p = os.path.join(D, name)
    return json.load(open(p)) if os.path.exists(p) else {}

def ci(name, kind):
    p = os.path.join(D, 'cratesio', name, kind + '.json')
    return json.load(open(p)) if os.path.exists(p) else None

def fmt(n):
    if n is None or n == '': return ''
    for unit, div in (('G', 1e9), ('M', 1e6), ('k', 1e3)):
        if n >= div: return f'{n / div:.1f}{unit}'
    return str(n)

def asked_set():
    """The packages that a build pulls in on some target (cargo vet's own graph): they need safe-to-deploy; the rest
    of the third-party graph is reached through dev edges only and needs safe-to-run."""
    g = load('vet-graph.json')
    if not isinstance(g, list): return None
    reach = {i for i, p in enumerate(g) if p['is_root']}; todo = list(reach)
    while todo:
        for d in g[todo.pop()]['normal_and_build_deps']:
            if d not in reach: reach.add(d); todo.append(d)
    return {(g[i]['name'], g[i]['version']) for i in reach}

def propose(key, name, group, kind, unsafe, native, a, hits, ours, c, rd, vc, asked):
    """The rule above; returns (proposal, reason)."""
    if group in ('other-system', 'unreached'): return '', 'not built on this system'
    bs = 'build-script' in kind; macro = 'macro' in kind
    if not (unsafe or native or bs or macro):
        return '', 'nothing to decide: no unsafe compiled, no C, no build script, no macro'
    dep = c.get('crate', {}).get('downloads') if c else None; deps = (rd or {}).get('meta', {}).get('total')
    signals = []
    if dep is not None: signals.append(f'{fmt(dep)} downloads')
    if deps is not None: signals.append(f'{fmt(deps)} crates depend on it')
    pub = ours and ours.get('published_by') and ours['published_by'].get('login')
    if pub: signals.append(f'published by {pub}')
    if vc.get('tag'): signals.append(f'tag {vc["tag"]}')
    vuln = [x for x in hits if x['kind'] in ('vulnerability', 'unsound')]
    unm = [x for x in hits if x['kind'] == 'unmaintained']
    ids = ', '.join(x['id'] for x in vuln)
    yanked = ours is not None and ours.get('yanked')
    if yanked and not vuln:
        best = next((x['via'] for x in a['deploy'] if x['via'] == 'review'), None)
        # the next version in the same minor that is not yanked: is it reviewed? (that is what the update brings)
        d = (c or {}).get('versions', [])
        newer = sorted((vet.semver(x['num']) for x in d if not x.get('yanked') and vet.semver(x['num']) > vet.semver(key.split()[1]) and vet.semver(x['num'])[:2] == vet.semver(key.split()[1])[:2]))
        nxt = '.'.join(map(str, newer[0][:3])) if newer else ''
        then = 'trust' if nxt and vet.certified(name, nxt) else 'owner has to look'
        return 'update first, then ' + then, \
               f"yanked on crates.io ({'reviewed for safe-to-deploy' if best else 'no review for safe-to-deploy'}; {', '.join(signals)})" + \
               (f"; {nxt}: {'reviewed' if then == 'trust' else 'no review'}" if nxt else '')
    if vuln:
        fixed = sorted({f for x in vuln for f in [x['fixed_compatible']] if f})
        if fixed and all(x['fixed_compatible'] for x in vuln):
            # what the update brings: the lowest fixed version, reviewed or not
            then = 'trust' if all(vet.certified(name, f) for f in fixed) else 'owner has to look'
            return 'update first, then ' + then, \
                   f"{ids} ({'; '.join(x['title'][:70] for x in vuln)}) hit {key.split()[1]}, fixed in {', '.join(fixed)} ({'reviewed for safe-to-deploy' if then == 'trust' else 'not reviewed'})"
        return 'owner has to look', f"{ids} hit {key.split()[1]} and no compatible fixed version exists (patched: {'; '.join(x['patched'] and ' '.join(x['patched']) or 'nothing' for x in vuln)})"
    if unm:
        return 'owner has to look', f"unmaintained ({', '.join(x['id'] for x in unm)}): {unm[0]['title'][:80]}"
    ok_key = 'deploy' if a.get('deploy') else 'run_only' if (asked == 'safe-to-run' and a.get('run_only')) else ''
    if ok_key:
        rev = [x for x in a[ok_key] if x['via'] == 'review']
        if rev:
            x = max(rev, key=lambda r: len(r['chain']))
            return ('trust' if ok_key == 'deploy' else 'trust for tests and tools'), \
                   f"reviewed for {asked} by {', '.join(sorted({i for r in rev for i in r['imports']}))} ({'full audit' if len(x['chain']) <= 1 else f'chain of {len(x['chain']) - 1} deltas'}; {'; '.join(x['from']) if x['from'] else 'no origin given'})" + \
                   (f'; google {a["ub"]["level"]}' if a.get('ub') else '')
        return 'owner has to look', f"no review of this version; only the wildcard audit of {', '.join(i for x in a[ok_key] for i in x['imports'])} for the publisher; {', '.join(signals)}"
    if a.get('run_only'):
        return 'owner has to look', f"reviewed for safe-to-run only, which does not cover a build; {', '.join(signals)}"
    return 'owner has to look', f"no audit of this version in the nine registries; {', '.join(signals)}" + \
           (f"; trusted publisher by {', '.join(sorted({x['import'] for x in a.get('trusted_hint', [])}))}" if a.get('trusted_hint') else '') + \
           (f"; google {a['ub']['level']}" if a.get('ub') else '')

def main():
    s = load('set.json'); usage = load('usage.json').get('usage', {}); rustc = load('unsafe_rustc.json').get('packages', {})
    text = load('unsafe_text.json'); audits = load('audits.json'); rustsec = load('rustsec.json'); vcs = load('vcs.json')
    proposals = load('proposals.json')
    excl = {**load('exclusive.json'), **load('exclusive_ploke-tui.json')}
    deploy_set = asked_set()
    names = collections.Counter(k.split()[0] for k, v in s.items() if v['group'] != 'other-system' and v['group'] != 'unreached')
    rows = []
    for key, v in sorted(s.items(), key=lambda kv: (kv[0].split()[0], kv[1]['id'])):
        name, ver = key.split(' ')
        u = usage.get(v['id'], {}); r = rustc.get(v['id']); t = text.get(key, {}); a = audits.get(key, {}); rs = rustsec.get(key, [])
        vc = vcs.get(key, {})
        c = ci(name, 'crate'); ow = ci(name, 'owners'); rd = ci(name, 'revdep')
        ours = next((x for x in (c or {}).get('versions', []) if x.get('num') == ver), None) if c else None
        hits = [x for x in rs if x['hit']]; other = [x for x in rs if not x['hit']]
        owners = ', '.join(o['login'] + (' (team)' if o.get('kind') == 'team' else '') for o in (ow or {}).get('users', []))
        pub = ''
        if ours:
            pb = ours.get('published_by'); tp = ours.get('trustpub_data')
            pub = (pb['login'] if pb else '') + (' trusted-publishing:' + tp.get('repository', '') if tp else '')
        kind = '+'.join(v['kinds']) or 'library'
        dep = a.get('deploy', [])
        kinds = ', '.join(f"{k.split('unsafe ')[-1]}={c2}" for k, c2 in sorted(r['kinds'].items(), key=lambda kv: -kv[1])) if r else ''
        native = sum(t.get('native', {}).values()) if t.get('native') else 0
        unsafe = r['total'] if r else 0
        # redundant: other versions of the same name that are built here; a proposal by hand may say more
        others = [k2.split()[1] for k2, v2 in s.items() if k2.split()[0] == name and k2 != key and v2['group'] not in ('other-system', 'unreached')]
        red = ('also ' + ', '.join(sorted(others))) if others else ''
        ex = excl.get(key)
        if ex and ex['of_member'] and ex['count'] >= 3:
            red = (red + '; ' if red else '') + f"{ex['count']} packages here only for it ({ex['unsafe_packages']} with unsafe, {ex['unsafe']})"
        p = proposals.get(key) or proposals.get(name) or {}
        asked = 'safe-to-run' if deploy_set is not None and (name, ver) not in deploy_set else 'safe-to-deploy'
        if p:
            proposal, reason = p.get('proposal', ''), p.get('reason', '')
        else:
            proposal, reason = propose(key, name, v['group'], kind, unsafe, native, a, hits, ours, c, rd, vc, asked)
        chain = u.get('chain') or u.get('chain_ws') or u.get('chain_dev') or []
        rows.append({
            'name': name, 'version': ver, 'group': v['group'], 'kind': kind,
            'through': ' > '.join(chain),
            'direct_of': ', '.join(sorted({m + ('' if k == 'normal' else ' (' + k + ')') for m, k in u.get('direct_of', [])})),
            'lines_in_code': u.get('lines_in_workspace', ''),
            'redundant': red,
            'unsafe_rustc': unsafe if v['group'] in ('program', 'build', 'tool', 'test') else '',
            'unsafe_kinds': kinds, 'unsafe_text': t.get('unsafe_text', ''), 'extern_blocks': t.get('extern_blocks', ''),
            'native_files': native,
            'vet_asked': asked if v['group'] not in ('other-system', 'unreached') else '',
            'vet_safe_to_deploy': '; '.join(sorted({('+'.join(x['imports']) or 'wildcard') + ' [' + x['via'] + ': ' + (', '.join(x['from']) if x['from'] else 'origin not given') + ']' for x in dep})),
            'vet_safe_to_run_only': 'yes' if not dep and a.get('run_only') else '',
            'ub_risk': a.get('ub', {}).get('level', ''),
            'wildcard': '; '.join(sorted({x['import'] + ' ' + (x['criteria'] if isinstance(x['criteria'], str) else '+'.join(x['criteria'])) for x in a.get('wildcard', [])})),
            'trusted_hint': '; '.join(sorted({x['import'] + ' ' + (x['criteria'] if isinstance(x['criteria'], str) else '+'.join(x['criteria'])) for x in a.get('trusted_hint', [])})),
            'violation': '; '.join(sorted({x['import'] + ':' + ','.join(x['criteria']) for x in a.get('violation', [])})),
            'rustsec_hit': '; '.join(f"{x['id']} {x['kind']}" + (' ' + ','.join(x['categories']) if x['categories'] else '') for x in hits),
            'rustsec_other': '; '.join(f"{x['id']} {x['kind']}" for x in other),
            'fixed_compatible': ', '.join(sorted({x['fixed_compatible'] for x in hits if x['fixed_compatible']})),
            'downloads': fmt((c or {}).get('crate', {}).get('downloads')), 'recent_downloads': fmt((c or {}).get('crate', {}).get('recent_downloads')),
            'last_release': ((c or {}).get('crate', {}).get('newest_version') or '') + ' ' + ((c or {}).get('crate', {}).get('updated_at') or '')[:10],
            'dependents': (rd or {}).get('meta', {}).get('total', ''),
            'owners': owners, 'publisher': pub, 'yanked': ('yes' if ours and ours.get('yanked') else 'no' if ours else ''),
            'tag': (vc.get('tag') or ('no tag for the packed commit' if vc.get('checked') else 'not checked')) + (' (packed from a dirty tree)' if vc.get('dirty') else ''),
            'proposal': proposal, 'reason': reason,
        })
    os.makedirs(OUT, exist_ok=True)
    with open(os.path.join(OUT, 'packages.tsv'), 'w', newline='') as f:
        w = csv.DictWriter(f, HEAD, delimiter='\t', lineterminator='\n')
        w.writeheader(); w.writerows(rows)
    print(len(rows), 'rows;', collections.Counter(r['group'] for r in rows))
    print('proposals:', collections.Counter(r['proposal'] for r in rows if r['proposal']).most_common())

if __name__ == '__main__':
    main()
