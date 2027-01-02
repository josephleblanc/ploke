"""Audits of the public cargo-vet registries for the exact versions of the lock file, by the rules of cargo-vet 0.10.5.

Rules (mozilla/cargo-vet at 0.10.5, src/resolver.rs `AuditGraph::build` and `search_for_path`, src/storage.rs
`fetch_single_imported_audit`, src/criteria.rs `CriteriaMapper`):
 * A full audit (`version = "x"`) is an edge None -> x; a delta (`delta = "a -> b"`) an edge a -> b. Each edge carries the
   criteria of its entry, with the `implies` of its own file expanded (safe-to-deploy implies safe-to-run).
 * A version v has criterion c if a path v -> .. -> None exists in which every edge has c (deltas followed backwards).
 * A criterion of a foreign file counts only when it is `safe-to-deploy` or `safe-to-run`, unless a project maps it;
   so Google's `ub-risk-*` is read apart: it says that the unsafe code itself was looked at.
 * A `wildcard-audits` entry has a source (crates.io user id, or a trusted publisher) and dates; it gives a full audit with
   its criteria for each version that this source published with start <= date (UTC) < end (resolver.rs: `all_wildcard_audits`).
 * A `trusted` entry of a foreign file vets nothing in cargo-vet 0.10.5: `AuditGraph::build` reads `trusted` from the
   project's own audits.toml only (resolver.rs: `trusteds = store.audits.trusted`); imported ones only feed the hints of
   `suggest` ("trusted by"). Here they are a signal apart: `trusted_hint`.
 * A `violation` for a version range: any audit inside the range with one of its criteria is a conflict, and cargo-vet
   refuses the whole crate. Here: our version inside the range is "violation" for that criterion.

Inputs: audits/*.audits.toml (the nine registries of cargo-vet's registry.toml), set.json, cratesio/<name>/crate.json.
Output: audits.json, one entry per package and version.
"""
import json, os, re, glob, tomllib, collections, datetime, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from semver_match import matches, parse
D = os.environ.get('DEPS_DATA', os.path.dirname(os.path.abspath(__file__)))

def semver(s):
    """A version of a lock file or of an audit, with `@git-rev` of cargo-vet left out: (major, minor, patch, prerelease)."""
    return parse(s.split('@')[0])

def load_registries():
    crit = {}; audits = collections.defaultdict(list); wild = collections.defaultdict(list); trusted = collections.defaultdict(list)
    for f in sorted(glob.glob(os.path.join(D, 'audits', '*.audits.toml'))):
        who = os.path.basename(f).split('.')[0]
        d = tomllib.load(open(f, 'rb'))
        crit[who] = d.get('criteria', {})
        for n, es in d.get('audits', {}).items():
            for e in es:
                e = dict(e); e['_import'] = who; audits[n].append(e)
        for n, es in d.get('wildcard-audits', {}).items():
            for e in es:
                e = dict(e); e['_import'] = who; wild[n].append(e)
        for n, es in d.get('trusted', {}).items():
            for e in es:
                e = dict(e); e['_import'] = who; trusted[n].append(e)
    return crit, audits, wild, trusted

def expanded(imp, crit, names):
    """The criteria named, with `implies` of the file `imp` expanded (cargo-vet's CriteriaMapper)."""
    names = [names] if isinstance(names, str) else list(names)
    out = set(); todo = list(names)
    while todo:
        x = todo.pop()
        if x in out: continue
        out.add(x)
        i = crit.get(imp, {}).get(x, {}).get('implies', [])
        todo += [i] if isinstance(i, str) else list(i)
    if 'safe-to-deploy' in out: out.add('safe-to-run')
    return out

def as_date(x):
    return x if isinstance(x, datetime.date) else datetime.date.fromisoformat(str(x)[:10])

def origin(e):
    for k in ('aggregated-from', 'imported-from'):
        v = e.get(k)
        if v:
            v = v if isinstance(v, str) else v[0]
            m = re.match(r'https?://[^/]+/([^/]+/[^/]+)', v)
            return m.group(1) if m else v
    return ''

def audited_versions(entries, crit, want):
    """Versions that have criterion `want` by full audits and chains of deltas (each edge with `want`)."""
    full = set(); edges = collections.defaultdict(set); by = collections.defaultdict(list)
    for e in entries:
        c = expanded(e['_import'], crit, e.get('criteria', []))
        if 'violation' in e or want not in c: continue
        if 'version' in e:
            v = semver(e['version']); full.add(v); by[v].append(e)
        elif 'delta' in e:
            a, b = (semver(x) for x in e['delta'].split('->'))
            edges[a].add(b)
    reach = set(full); todo = list(full)
    while todo:
        for b in edges[todo.pop()]:
            if b not in reach: reach.add(b); todo.append(b)
    return reach, by, edges, full

def path_to_full(v, edges, full, by):
    """The chain of deltas from a full audit to v, for the report."""
    back = collections.defaultdict(set)
    for a, bs in edges.items():
        for b in bs: back[b].add(a)
    q = collections.deque([(v, [v])]); seen = {v}
    while q:
        x, p = q.popleft()
        if x in full: return p[::-1]
        for a in back[x]:
            if a not in seen: seen.add(a); q.append((a, p + [a]))
    return None

_registries = None
def registries():
    global _registries
    if _registries is None: _registries = load_registries()
    return _registries

def source_of(x):
    """Who published a version record of crates.io: a user id, or a trusted publisher (cargo-vet's two sources)."""
    return {'user-id': x['published_by']['id']} if x.get('published_by') else (
        {'trusted-publisher': 'github:' + x['trustpub_data']['repository']} if x.get('trustpub_data') else None)

def crate_info(name):
    ci = os.path.join(D, 'cratesio', name, 'crate.json')
    return json.load(open(ci)) if os.path.exists(ci) else {}

def wildcard_full(name, d, want):
    """The versions that the wildcard entries of `name` reify as full audits with criterion `want`: every version that the
    source published between start and end (resolver.rs `all_wildcard_audits`)."""
    crit, audits, wild, trusted = registries()
    out = set()
    for e in wild.get(name, []):
        if want not in expanded(e['_import'], crit, e.get('criteria', [])): continue
        es = {k: v for k, v in e.items() if k in ('user-id', 'trusted-publisher')}
        for x in d.get('versions', []):
            if source_of(x) == es and as_date(e['start']) <= as_date(x['created_at'][:10]) < as_date(e['end']): out.add(semver(x['num']))
    return out

def reaches(name, version, d=None, want='safe-to-deploy'):
    """How `version` of `name` gets criterion `want` (None when it does not): the chain, the registries that take part,
    their origin repositories, and `via`: review, wildcard (the version itself, by publisher), wildcard+delta."""
    crit, audits, wild, trusted = registries()
    entries = audits.get(name, []); d = crate_info(name) if d is None else d
    reach, by, edges, full = audited_versions(entries, crit, want)
    full_wild = wildcard_full(name, d, want)
    reach |= full_wild; todo = list(full_wild)
    while todo:
        for b in edges[todo.pop()]:
            if b not in reach: reach.add(b); todo.append(b)
    sv = semver(version)
    if sv not in reach: return None
    full_all = full | full_wild
    chain = path_to_full(sv, edges, full, by) or path_to_full(sv, edges, full_all, by)
    # the entries that take part: the full audit at the start, and the deltas along the chain
    who = set(); orgs = set()
    for e in (entries if chain else []):
        c = expanded(e['_import'], crit, e.get('criteria', []))
        if 'violation' in e or want not in c: continue
        if 'version' in e and chain and semver(e['version']) == chain[0]: who.add(e['_import']); orgs.add(origin(e))
        if 'delta' in e:
            a, b = (semver(x) for x in e['delta'].split('->'))
            if any(a == x and b == y for x, y in zip(chain, chain[1:])): who.add(e['_import']); orgs.add(origin(e))
    via = ('review' if chain[0] in full else 'wildcard' if len(chain) == 1 else 'wildcard+delta') if chain else 'wildcard'
    return {'imports': sorted(who), 'from': sorted(orgs), 'via': via,
            'chain': ['.'.join(map(str, x[:3])) + ('-' + '.'.join(str(i[1]) for i in x[3]) if x[3] else '') for x in chain] if chain else []}

def certified(name, version, want='safe-to-deploy'):
    """For table.py: is this version reviewed for `want`? (What the update of an advisory would bring.)"""
    return reaches(name, version, None, want) is not None

if __name__ == '__main__':
    crit, audits, wild, trusted = load_registries()
    s = json.load(open(os.path.join(D, 'set.json')))
    out = {}
    for key, v in s.items():
        name, ver = key.split(' '); sv = semver(ver)
        row = {'deploy': [], 'run_only': [], 'ub': {}, 'wildcard': [], 'trusted_hint': [], 'violation': [], 'conflict': [],
               'audited_other': [], 'wildcard_not_applied': [], 'trusted_not_applied': []}
        entries = audits.get(name, [])
        # violations against our version (cargo-vet: a conflict with any audit inside the range; here: the version is in the range)
        for e in entries:
            if 'violation' not in e: continue
            try:
                hit = matches(ver, e['violation'])
            except ValueError:
                hit = False
            if hit:
                row['violation'].append({'import': e['_import'], 'criteria': sorted(expanded(e['_import'], crit, e.get('criteria', []))), 'range': e['violation'], 'notes': (e.get('notes') or '')[:200]})
        # wildcard entries that apply to our version: full audits with their criteria (cargo-vet reifies them so)
        ci = os.path.join(D, 'cratesio', name, 'crate.json')
        d = json.load(open(ci)) if os.path.exists(ci) else {}
        info = next((x for x in d.get('versions', []) if x.get('num') == ver), None)
        if info:
            when = as_date(info['created_at'][:10])
            src = {'user-id': info['published_by']['id']} if info.get('published_by') else (
                {'trusted-publisher': 'github:' + info['trustpub_data']['repository']} if info.get('trustpub_data') else None)
            for e in wild.get(name, []):
                es = {k: v for k, v in e.items() if k in ('user-id', 'trusted-publisher')}
                rec = {'import': e['_import'], 'source': es, 'criteria': e.get('criteria'), 'start': str(e.get('start')), 'end': str(e.get('end'))}
                if src == es and as_date(e['start']) <= when < as_date(e['end']):
                    row['wildcard'].append(rec)
                else:
                    row['wildcard_not_applied'].append({**rec, 'published_by': src, 'published': str(when), 'why': 'other publisher' if src != es else 'outside dates'})
            for e in trusted.get(name, []):
                es = {k: v for k, v in e.items() if k in ('user-id', 'trusted-publisher')}
                rec = {'import': e['_import'], 'source': es, 'criteria': e.get('criteria'), 'start': str(e.get('start')), 'end': str(e.get('end'))}
                if src == es and as_date(e['start']) <= when < as_date(e['end']): row['trusted_hint'].append(rec)
                else: row['trusted_not_applied'].append({**rec, 'published_by': src, 'published': str(when), 'why': 'other publisher' if src != es else 'outside dates'})
            row['publisher'] = {'source': src, 'published': str(when), 'yanked': info.get('yanked')}
        for want, bucket in (('safe-to-deploy', 'deploy'), ('safe-to-run', 'run_only')):
            got = reaches(name, ver, d, want)
            if got:
                row[bucket].append(got)
            else:
                reach, _, _, _ = audited_versions(entries, crit, want)
                if reach:
                    top = max(reach)
                    row['audited_other'].append({'criterion': want, 'best_audited': '.'.join(map(str, top[:3])), 'count': len(reach)})
        # Google's ub-risk: the best (lowest) level that an audit or chain gives for our version
        for level in range(0, 5):
            reach, by, edges, full = audited_versions(entries, crit, f'ub-risk-{level}')
            if sv in reach:
                row['ub'] = {'level': f'ub-risk-{level}', 'imports': sorted({e['_import'] for e in entries if f'ub-risk-{level}' in expanded(e['_import'], crit, e.get('criteria', []))})}; break
        out[key] = row
    json.dump(out, open(os.path.join(D, 'audits.json'), 'w'), indent=0, sort_keys=True)
    c = collections.Counter()
    for k, r in out.items():
        c[('safe-to-deploy (' + r['deploy'][0]['via'] + ')') if r['deploy'] else 'safe-to-run only' if r['run_only'] else 'none'] += 1
    print(len(out), 'packages', dict(c))
    print('violations hit:', [(k, v) for k, r in out.items() for v in r['violation']])
    print('ub-risk:', collections.Counter(r['ub'].get('level') for r in out.values()))
