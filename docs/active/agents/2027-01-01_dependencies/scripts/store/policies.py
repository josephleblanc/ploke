"""Print a policy that asks only `safe-to-run` of every package and version of the lock file (for the second run of cargo
vet; the key is `name:version`, as cargo-vet wants it when a crate is in the graph in several versions)."""
import json, os
D = os.environ.get('DEPS_DATA', os.path.dirname(os.path.abspath(__file__)))
s = json.load(open(os.path.join(D, 'set.json')))
print('# Second run: ask only safe-to-run of every package and version, to tell "safe-to-run only" from "nothing".')
for key in sorted(k for k, v in s.items() if v['source'].startswith('registry+')):
    print(f'[policy."{key.replace(" ", ":")}"]\ncriteria = ["safe-to-run"]\n')
