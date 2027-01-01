"""RustSec: which advisories of the database (github.com/rustsec/advisory-db, a clone in advisory-db/) hit the versions
of the lock file, which of them name the function that is at fault, and whether a version that fixes it is compatible.

Rules of the database (RUSTSEC.md of the database): a version is affected when it matches none of `versions.patched` and
none of `versions.unaffected`; `informational` marks an advisory that is not a vulnerability ("unsound", "unmaintained",
"notice"); `[affected.functions]` names the functions at fault with their own ranges; `withdrawn` takes an advisory back.

Inputs: advisory-db/, set.json, cratesio/<name>/crate.json (for the fixed version), the code of the workspace (crates/,
proc_macros/, xtask/) and the sources of the packages (a search for the name of the function at fault; text only).
Output: rustsec.json
"""
import json, os, re, glob, tomllib, collections, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from semver_match import matches, parse
D = os.environ.get('DEPS_DATA', os.path.dirname(os.path.abspath(__file__)))
ROOT = os.environ.get('PLOKE_ROOT', os.path.abspath(os.path.join(D, '..', '..')))

def advisories():
    out = collections.defaultdict(list)
    for f in glob.glob(os.path.join(D, 'advisory-db', 'crates', '*', '*.md')):
        t = open(f, encoding='utf-8').read()
        m = re.search(r'```toml\n(.*?)```', t, re.S)
        if not m: continue
        d = tomllib.loads(m.group(1))
        a = d['advisory']
        if 'withdrawn' in a: continue
        title = re.search(r'^# (.*)', t, re.M)
        out[a['package']].append({
            'id': a['id'], 'date': str(a.get('date', '')), 'informational': a.get('informational'),
            'categories': a.get('categories', []), 'title': title.group(1) if title else '',
            'patched': d.get('versions', {}).get('patched', []), 'unaffected': d.get('versions', {}).get('unaffected', []),
            'functions': d.get('affected', {}).get('functions', {}),
            'arch': d.get('affected', {}).get('arch'), 'os': d.get('affected', {}).get('os'),
            'url': a.get('url'), 'aliases': a.get('aliases', []),
        })
    return out

def load_code(dirs):
    code = {}
    for sd in dirs:
        p = os.path.join(ROOT, sd)
        for r, ds, fs in os.walk(p):
            ds[:] = [x for x in ds if x not in ('target', 'node_modules', '.git')]
            for f in fs:
                if f.endswith('.rs'):
                    code[os.path.relpath(os.path.join(r, f), ROOT)] = open(os.path.join(r, f), errors='replace').read()
    return code

def uses(code, func):
    """Lines of the code of the workspace that call the function at fault (text only).
    For a method `..Type::name`: a line with `Type::name(`, or a line with `.name(` in a file that names the type.
    For a free function `crate::..::name`: a line with the path `crate::..::name(`, or a bare `name(` in a file that
    imports it (`use crate::name`, `use crate::{.. name ..}`, `use crate::*`). Returns {member: lines}."""
    segs = func.split('::')
    name = segs[-1]
    if name in ('<', '*', ''): return {}
    typ = segs[-2] if len(segs) >= 2 and segs[-2][:1].isupper() else None
    word = lambda w: re.compile(r'(?<![\w])' + re.escape(w) + r'(?![\w])')
    hits = collections.Counter()
    for f, t in code.items():
        lines = [l for l in t.splitlines() if not l.strip().startswith('//')]
        if typ:
            named = any(word(typ).search(l) for l in lines)
            c = sum(1 for l in lines if re.search(re.escape(typ) + r'\s*::\s*' + re.escape(name) + r'\s*\(', l) or
                    (named and re.search(r'\.\s*' + re.escape(name) + r'\s*\(', l)))
        else:
            crate = segs[0]
            qualified = re.compile(r'(?<![\w])' + re.escape(crate) + r'\s*::\s*(?:\w+\s*::\s*)*' + re.escape(name) + r'\s*\(')
            imported = re.compile(r'(?<![\w])use\s+' + re.escape(crate) + r'\s*::\s*(?:\{[^}]*\b' + re.escape(name) + r'\b[^}]*\}|' + re.escape(name) + r'(?![\w])|\*)')
            imp = any(imported.search(l) for l in lines)
            c = sum(1 for l in lines if qualified.search(l) or (imp and re.search(r'(?<![\w.])' + re.escape(name) + r'\s*\(', l)))
        if c:
            parts = f.split('/')
            hits['/'.join(parts[:2]) if parts[0] in ('crates', 'proc_macros') else parts[0]] += c
    return dict(hits)

if __name__ == '__main__':
    adv = advisories()
    s = json.load(open(os.path.join(D, 'set.json')))
    code = load_code(['crates', 'proc_macros', 'xtask'])
    out = {}
    n = collections.Counter()
    for key, v in s.items():
        name, ver = key.split(' ')
        if name not in adv: continue
        rows = []
        for a in adv[name]:
            hit = not any(matches(ver, r) for r in a['patched']) and not any(matches(ver, r) for r in a['unaffected'])
            kind = a['informational'] or 'vulnerability'
            # the functions at fault in our version, and whether the code of the workspace names them
            funcs = {f: r for f, r in a['functions'].items() if not r or any(matches(ver, x) for x in (r if isinstance(r, list) else [r]))}
            u = {}
            for f in funcs: u.update(uses(code, f))
            fixed = None
            ci = os.path.join(D, 'cratesio', name, 'crate.json')
            if os.path.exists(ci):
                vs = [x['num'] for x in json.load(open(ci)).get('versions', []) if not x.get('yanked') and not parse(x['num'])[3]]
                ours = parse(ver)
                same = (lambda p: p[:2] == ours[:2]) if ours[0] == 0 else (lambda p: p[0] == ours[0])
                cands = [x for x in vs if parse(x) > ours and same(parse(x)) and any(matches(x, r) for r in a['patched'])]
                fixed = min(cands, key=parse) if cands else None
            rows.append({'id': a['id'], 'date': a['date'], 'kind': kind, 'categories': a['categories'], 'title': a['title'],
                         'hit': hit, 'functions': sorted(funcs), 'used_in': u, 'fixed_compatible': fixed,
                         'patched': a['patched'], 'os': a['os'], 'arch': a['arch'], 'url': a['url']})
            n['hits' if hit else 'not hit'] += 1; n['hit ' + kind] += hit
        out[key] = rows
    json.dump(out, open(os.path.join(D, 'rustsec.json'), 'w'), indent=0, sort_keys=True)
    print(len(adv), 'packages with advisories in the database;', len(out), 'packages of the lock file with advisories;', dict(n))
    for key, rows in sorted(out.items()):
        for r in rows:
            if r['hit']:
                print(key, '|', r['id'], r['kind'], ','.join(r['categories']), '|', r['title'][:70], '| functions:', r['functions'], '| used in:', r['used_in'], '| fixed:', r['fixed_compatible'])
