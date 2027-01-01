"""The numbers of the report, each one printed from the files, so that the report has only what a script saw.

    python3 summary.py
"""
import json, os, csv, collections
D = os.environ.get('DEPS_DATA', os.path.dirname(os.path.abspath(__file__)))
T = os.path.join(os.environ.get('PLOKE_ROOT', os.path.abspath(os.path.join(D, '..', '..'))), 'docs', 'active', 'agents', '2027-01-01_dependencies', 'packages.tsv')
rows = list(csv.DictReader(open(T), delimiter='\t'))
s = json.load(open(os.path.join(D, 'set.json'))); a = json.load(open(os.path.join(D, 'audits.json')))
rustc = json.load(open(os.path.join(D, 'unsafe_rustc.json'))); text = json.load(open(os.path.join(D, 'unsafe_text.json')))
rs = json.load(open(os.path.join(D, 'rustsec.json'))); vcs = json.load(open(os.path.join(D, 'vcs.json')))
built = ('program', 'build', 'tool', 'test')

def n(r, f):
    try: return int(r[f])
    except ValueError: return 0

print('## 1. The set')
for g in ('program', 'build', 'tool', 'test', 'other-system', 'unreached'):
    rs_ = [r for r in rows if r['group'] == g]
    print(f"{g}: {len(rs_)} packages; with unsafe by rustc: {sum(1 for r in rs_ if n(r, 'unsafe_rustc'))}; unsafe hits by rustc: {sum(n(r, 'unsafe_rustc') for r in rs_)}; "
          f"with the token unsafe in any file: {sum(1 for r in rs_ if n(r, 'unsafe_text'))}; with C or assembly files: {sum(1 for r in rs_ if n(r, 'native_files'))}; "
          f"build scripts: {sum(1 for r in rs_ if 'build-script' in r['kind'])}; macros: {sum(1 for r in rs_ if 'macro' in r['kind'])}")
prog = [r for r in rows if r['group'] == 'program']
print('program without macros:', sum(1 for r in prog if 'macro' not in r['kind']), '; with unsafe by rustc:', sum(1 for r in prog if 'macro' not in r['kind'] and n(r, 'unsafe_rustc')),
      '; by text:', sum(1 for r in prog if 'macro' not in r['kind'] and n(r, 'unsafe_text')), '; text tokens in the program:', sum(n(r, 'unsafe_text') for r in prog))
print('compiled by the check:', rustc['compiled'])
print('names in several versions (built here):', sum(1 for name, c in collections.Counter(r['name'] for r in rows if r['group'] in built).items() if c > 1),
      'extra copies:', sum(c - 1 for name, c in collections.Counter(r['name'] for r in rows if r['group'] in built).items() if c > 1))
print('unsafe by kind in the program:', dict(sum((collections.Counter({k: int(v) for k, v in (x.rsplit('=', 1) for x in r['unsafe_kinds'].split(', '))}) for r in prog if r['unsafe_kinds']), collections.Counter()).most_common()))

print('\n## 2. Audits (nine registries of cargo-vet, default mapping of criteria)')
import glob, tomllib
for f in sorted(glob.glob(os.path.join(D, 'audits', '*.audits.toml'))):
    d = tomllib.load(open(f, 'rb')); nm = os.path.basename(f).split('.')[0]
    au = d.get('audits', {}); wc = d.get('wildcard-audits', {}); tr = d.get('trusted', {}); cr = d.get('criteria', {})
    vi = sum(1 for es in au.values() for e in es if 'violation' in e)
    print(f"{nm}: criteria {sorted(cr)}; audit entries {sum(len(v) for v in au.values())} for {len(au)} packages ({vi} violations); wildcard-audits {sum(len(v) for v in wc.values())} for {len(wc)} packages; trusted {sum(len(v) for v in tr.values())} for {len(tr)} packages")
for g in ('program', 'build', 'tool', 'test'):
    rs_ = [r for r in rows if r['group'] == g]
    review = [r for r in rs_ if '[review' in r['vet_safe_to_deploy']]
    wild = [r for r in rs_ if r['vet_safe_to_deploy'] and '[review' not in r['vet_safe_to_deploy']]
    run = [r for r in rs_ if not r['vet_safe_to_deploy'] and r['vet_safe_to_run_only'] == 'yes']
    hint = [r for r in rs_ if r['trusted_hint']]
    ub = collections.Counter(r['ub_risk'] for r in rs_ if r['ub_risk'])
    print(f"{g}: {len(rs_)} packages; safe-to-deploy by review: {len(review)}; by wildcard only: {len(wild)}; safe-to-run only: {len(run)}; nothing: {len(rs_) - len(review) - len(wild) - len(run)}; "
          f"trusted-publisher hint: {len(hint)}; ub-risk: {dict(ub)}")
    uns = [r for r in rs_ if n(r, 'unsafe_rustc')]
    print(f"   of the {len(uns)} with unsafe by rustc: review {sum(1 for r in uns if '[review' in r['vet_safe_to_deploy'])}, wildcard only {sum(1 for r in uns if r['vet_safe_to_deploy'] and '[review' not in r['vet_safe_to_deploy'])}, "
          f"safe-to-run only {sum(1 for r in uns if not r['vet_safe_to_deploy'] and r['vet_safe_to_run_only'] == 'yes')}, nothing {sum(1 for r in uns if not r['vet_safe_to_deploy'] and r['vet_safe_to_run_only'] != 'yes')}; "
          f"google ub-risk-0/1/2: {sum(1 for r in uns if r['ub_risk'] in ('ub-risk-0', 'ub-risk-1', 'ub-risk-2'))}")
who = collections.Counter(i for r in rows for i in {x.split(' [')[0] for x in r['vet_safe_to_deploy'].split('; ') if x})
print('who reviews (packages of all groups):', dict(who))
print('violations that hit our versions:', [(r['name'], r['version'], r['violation']) for r in rows if r['violation']])

print('\n## 3. RustSec')
hits = [(r, x) for r in rows for x in rs.get(r['name'] + ' ' + r['version'], []) if x['hit']]
for g in ('program', 'build', 'tool', 'test', 'other-system', 'unreached'):
    h = [(r, x) for r, x in hits if r['group'] == g]
    print(f"{g}: {len(h)} hits in {len({r['name'] for r, x in h})} packages:", dict(collections.Counter(x['kind'] for r, x in h)),
          'with a compatible fixed version:', sum(1 for r, x in h if x['fixed_compatible']), '; function named and used in our code:', [(r['name'], x['id'], x['used_in']) for r, x in h if x['used_in']])
print('advisories in the database for packages of the lock file:', sum(len(v) for v in rs.values()), '; not hitting:', sum(1 for v in rs.values() for x in v if not x['hit']))
print('advisory files in the clone:', len(glob.glob(os.path.join(D, 'advisory-db', 'crates', '*', '*.md'))))
print('unmaintained hits (built here):', sorted(r['name'] + ' ' + r['version'] + ' ' + x['id'] for r, x in hits if r['group'] in built and x['kind'] == 'unmaintained'))
print('unsound hits (built here):', sorted(r['name'] + ' ' + r['version'] + ' ' + x['id'] + (' used in ' + ','.join(x['used_in']) if x['used_in'] else '') for r, x in hits if r['group'] in built and x['kind'] == 'unsound'))
print('vulnerability hits (built here):', sorted(r['name'] + ' ' + r['version'] + ' ' + x['id'] + (' used in ' + ','.join(x['used_in']) if x['used_in'] else '') for r, x in hits if r['group'] in built and x['kind'] == 'vulnerability'))

print('\n## 4. Who stands behind it')
owners_all = set(); teams_all = set()
for r in rows:
    if r['group'] not in built: continue
    p = os.path.join(D, 'cratesio', r['name'], 'owners.json')
    if os.path.exists(p):
        for o in json.load(open(p)).get('users', []): (teams_all if o.get('kind') == 'team' else owners_all).add(o['login'])
print('distinct owners of the built packages (crates.io):', len(owners_all), 'users,', len(teams_all), 'teams')
for g in ('program', 'build', 'tool', 'test'):
    rs_ = [r for r in rows if r['group'] == g]
    tp = [r for r in rs_ if 'trusted-publishing' in r['publisher']]
    teams = [r for r in rs_ if '(team)' in r['owners']]
    print(f"{g}: facts of crates.io: {sum(1 for r in rs_ if r['downloads'])}; published through trusted publishing: {len(tp)}; yanked: {sum(1 for r in rs_ if r['yanked'] == 'yes')}; "
          f"owned by a team: {len(teams)}; tag checked: {sum(1 for r in rs_ if r['tag'] not in ('', 'not checked'))}; at a tag: {sum(1 for r in rs_ if r['tag'] not in ('', 'not checked', 'no tag for the packed commit'))}; "
          f"no tag for the packed commit: {sum(1 for r in rs_ if r['tag'] == 'no tag for the packed commit')}")
    dl = sorted((n(r, 'downloads'), r['name']) for r in rs_ if r['downloads'])
    ours = [next((x for x in (json.load(open(os.path.join(D, 'cratesio', r['name'], 'crate.json')))['versions'] if os.path.exists(os.path.join(D, 'cratesio', r['name'], 'crate.json')) else []) if x.get('num') == r['version']), None) for r in rs_]
    vd = [x['downloads'] for x in ours if x]
    print(f"   downloads of our versions: >=10M: {sum(1 for v in vd if v >= 10_000_000)}, 1M..10M: {sum(1 for v in vd if 1_000_000 <= v < 10_000_000)}, <1M: {sum(1 for v in vd if v < 1_000_000)}; dependents >=1000: {sum(1 for r in rs_ if n(r,'dependents') >= 1000)}")
old = sorted(r['name'] + ' ' + r['last_release'][-10:] for r in prog if r['last_release'] and r['last_release'][-10:] < '2025-01-01')
print('last release of the crate older than 2 years (program):', len(old), old)
print('pinned in ploke-common and named by no code:', sorted(r['name'] + ' ' + r['version'] for r in rows if r['direct_of'] == 'ploke-common' and n(r, 'lines_in_code') == 0))

print('\n## 5 and 6. Use, redundancy, proposals')
print('direct dependencies of members (built here):', sum(1 for r in rows if r['direct_of']), '; direct with 0 lines named in the code (outside ploke-common):', [(r['name'], r['direct_of']) for r in rows if r['direct_of'] and 'ploke-common' not in r['direct_of'] and n(r, 'lines_in_code') == 0])
print('lines named in the code of the workspace, by direct dependency (program group):', sorted(((n(r, 'lines_in_code'), r['name']) for r in prog if r['direct_of'])))
print('proposals:', dict(collections.Counter(r['proposal'] for r in rows if r['group'] in built)))
print('trust by rule (program):', sorted(r['name'] + ' ' + r['version'] for r in prog if r['proposal'] == 'trust'))
print('update first (built here):', sorted(r['name'] + ' ' + r['version'] + ' ' + r['fixed_compatible'] for r in rows if r['group'] in built and r['proposal'].startswith('update')))
print('redundant column (built here):', sum(1 for r in rows if r['group'] in built and r['redundant']))
ex = json.load(open(os.path.join(D, 'exclusive_ploke-tui.json')))
prog_ex = sorted(((v['count'], v['unsafe'], v['unsafe_packages'], k) for k, v in ex.items() if v.get('of_member')), reverse=True)
print('direct dependencies of ploke-tui with the packages that go when they go (count, unsafe, packages with unsafe, direct dependency):', [(c, u, up, k) for c, u, up, k in prog_ex if c >= 3])
print('unsafe of the program that goes with them:', sum(u for c, u, up, k in prog_ex))
print('packed from a dirty tree (built here):', sorted(r['name'] + ' ' + r['version'] for r in rows if r['group'] in built and 'dirty' in r['tag']))
print('without vcs information (built here):', sorted(r['name'] + ' ' + r['version'] for r in rows if r['group'] in built and r['tag'] == 'not checked'))

print('\n## 7. The rules on the named crates')
for nm in 'bytes tokio serde_json anyhow crossbeam-channel crossbeam-deque crossbeam-epoch crossbeam-queue crossbeam-utils openssl ring lru memmap2 sqlite onig cozo'.split():
    for r in rows:
        if r['name'] == nm and r['group'] in built:
            print(f"{r['name']} {r['version']} [{r['group']}] unsafe={r['unsafe_rustc']} extern={r['extern_blocks']} native={r['native_files']} kind={r['kind']} | asked={r['vet_asked']} deploy={r['vet_safe_to_deploy'][:90]} run={r['vet_safe_to_run_only']} ub={r['ub_risk']} | rustsec={r['rustsec_hit'][:70]} fix={r['fixed_compatible']} | publisher={r['publisher']} tag={r['tag']} => {r['proposal']}")
