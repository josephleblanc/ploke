"""Fetch the nine audit files that registry.toml of mozilla/cargo-vet names, one request a second (make.sh clones cargo-vet)."""
import tomllib, subprocess, time, os
D = os.environ.get('DEPS_DATA', os.path.dirname(os.path.abspath(__file__)))
r = tomllib.load(open(os.path.join(D, 'cargo-vet', 'registry.toml'), 'rb'))['registry']
for n, v in r.items():
    subprocess.run(['curl', '-sS', '-L', '-A', 'dependency-review-script/1.0 (reads public audit files; no contact address)',
                    '-o', os.path.join(D, 'audits', n + '.audits.toml'), v['url']], check=True)
    print(n, v['url'])
    time.sleep(1.05)
