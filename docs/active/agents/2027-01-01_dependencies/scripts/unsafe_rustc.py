"""What rustc 1.101.0 compiles for this workspace on x86_64 Linux, and how much `unsafe` is in it.

Input: check.json, the output of
    RUSTFLAGS="--cap-lints allow --force-warn unsafe_code" cargo check --workspace --tests --locked --offline --message-format=json
(`--cap-lints allow` after cargo's own `--cap-lints allow` for packages from the registry, then the lint forced to warn;
rustc takes the last one). The lint `unsafe_code` reports each `unsafe` block, function, method, trait, impl and extern
block, and the attributes `no_mangle`, `export_name`, `link_section`; raw pointers, `static mut` and unions are not reported.

Output: unsafe_rustc.json, for each package id: the count by kind and by target kind (lib, bin, test, custom-build).
"""
import json, os, re, collections
D = os.environ.get('DEPS_DATA', os.path.dirname(os.path.abspath(__file__)))
KINDS = ['unsafe block', 'unsafe function', 'unsafe method (declaration)', 'unsafe method (implementation)',
         'unsafe trait (declaration)', 'unsafe trait (implementation)', 'unsafe extern block', 'unsafe attribute']

def kind_of(msg):
    if msg.startswith('usage of an `unsafe` block'): return 'unsafe block'
    if msg.startswith('declaration of an `unsafe` function'): return 'unsafe function'
    if msg.startswith('declaration of an `unsafe` method'): return 'unsafe method (declaration)'
    if msg.startswith('implementation of an `unsafe` method'): return 'unsafe method (implementation)'
    if msg.startswith('declaration of an `unsafe` trait'): return 'unsafe trait (declaration)'
    if msg.startswith('implementation of an `unsafe` trait'): return 'unsafe trait (implementation)'
    if msg.startswith('usage of an `unsafe extern` block') or msg.startswith('usage of an `unsafe external` block'): return 'unsafe extern block'
    if msg.startswith('usage of the unsafe `') or msg.startswith('usage of `core::arch::global_asm`'): return 'unsafe attribute'
    return 'other: ' + msg

if __name__ == '__main__':
    per = collections.defaultdict(lambda: {'kinds': collections.Counter(), 'targets': collections.Counter(), 'other': collections.Counter()})
    compiled = collections.Counter()
    for l in open(os.path.join(D, 'check.json')):
        try: d = json.loads(l)
        except Exception: continue
        if d.get('reason') == 'compiler-message':
            m = d['message']; code = (m.get('code') or {}).get('code')
            if code == 'unsafe_code':
                k = kind_of(m['message'])
                per[d['package_id']]['kinds'][k] += 1
                per[d['package_id']]['targets'][' '.join(d['target']['kind'])] += 1
        elif d.get('reason') == 'build-script-executed':
            compiled['custom-build (run)'] += 1
        elif d.get('reason') == 'compiler-artifact':
            compiled[' '.join(d['target']['kind']) + (' (fresh)' if d.get('fresh') else '')] += 1
    out = {}
    for pid, v in per.items():
        out[pid] = {'total': sum(v['kinds'].values()), 'kinds': dict(v['kinds']), 'targets': dict(v['targets'])}
    json.dump({'packages': out, 'compiled': dict(compiled)}, open(os.path.join(D, 'unsafe_rustc.json'), 'w'), indent=0, sort_keys=True)
    print('compiled:', dict(compiled))
    print(len(out), 'packages with unsafe_code warnings;', sum(v['total'] for v in out.values()), 'warnings')
    others = collections.Counter()
    for v in per.values():
        for k, c in v['kinds'].items():
            if k.startswith('other'): others[k] += c
    print('unclassified kinds:', dict(others))
    tc = collections.Counter()
    for v in per.values(): tc.update(v['targets'])
    print('by target kind:', dict(tc))
