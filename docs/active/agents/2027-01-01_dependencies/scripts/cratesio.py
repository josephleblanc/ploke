"""Fetch public crates.io facts for each outside package name, politely: one request a second, a general User-Agent,
nothing about the owner or the project. Resumable: a file that exists is not asked for again.

    python3 cratesio.py fetch     # all names from set.json (registry packages only)
    python3 cratesio.py missing   # list what is still missing
"""
import json, os, subprocess, sys, time
D = os.environ.get('DEPS_DATA', os.path.dirname(os.path.abspath(__file__)))
OUT = os.path.join(D, 'cratesio')
UA = 'dependency-review-script/1.0 (reads facts about packages of a lock file; no contact address)'
URL = {
    'crate': 'https://crates.io/api/v1/crates/{}',
    'owners': 'https://crates.io/api/v1/crates/{}/owners',
    'revdep': 'https://crates.io/api/v1/crates/{}/reverse_dependencies?per_page=1',
}

def names():
    s = json.load(open(os.path.join(D, 'set.json')))
    return sorted({k.split()[0] for k, v in s.items() if v['source'].startswith('registry+')})

def get(name, kind):
    d = os.path.join(OUT, name)
    os.makedirs(d, exist_ok=True)
    f = os.path.join(d, kind + '.json')
    if os.path.exists(f):
        return
    for attempt in range(6):
        r = subprocess.run(['curl', '-sS', '-L', '-A', UA, '-o', f + '.part', '-w', '%{http_code}', URL[kind].format(name)],
                           capture_output=True, text=True)
        code = r.stdout.strip()
        if code == '200':
            os.replace(f + '.part', f)
            return
        if code == '429' or code == '':
            time.sleep(30 * (attempt + 1))
            continue
        # 404: the crate is gone or never existed; keep the answer with its code
        json.dump({'http_code': code}, open(f, 'w'))
        os.remove(f + '.part') if os.path.exists(f + '.part') else None
        return
    json.dump({'http_code': 'failed'}, open(f, 'w'))

if __name__ == '__main__':
    cmd = sys.argv[1] if len(sys.argv) > 1 else 'fetch'
    ns = names()
    todo = [(n, k) for n in ns for k in URL]
    if cmd == 'missing':
        miss = [(n, k) for n, k in todo if not os.path.exists(os.path.join(OUT, n, k + '.json'))]
        print(len(todo), 'requests;', len(miss), 'missing;', len(ns), 'names')
        sys.exit()
    t0 = time.time()
    for i, (n, k) in enumerate(todo):
        get(n, k)
        time.sleep(1.05)
        if i % 200 == 0:
            print(i, len(todo), round(time.time() - t0), 's', flush=True)
    print('done', len(todo), round(time.time() - t0), 's')
