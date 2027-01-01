"""Is the package of crates.io the same as the source at the tag of its repository? Cheap check, without a clone:
the `.crate` file that cargo downloaded holds `.cargo_vcs_info.json` with the commit it was packed from; `git ls-remote
--tags` of the repository gives the commit of each tag. Both equal: the package is the tagged source (the tag is named by the usual forms, or found as the tag that points at the
packed commit). No tag at that commit: the package was made from another commit (a commit after the tag, a branch), which is
not wrong, only not checked here; `dirty` says that the working tree had changes that were not committed when it was packed.

    python3 vcs.py            # writes vcs.json: for each package (name version): repository, sha1, dirty, tag or None
"""
import json, os, re, glob, tarfile, subprocess, time, collections
D = os.environ.get('DEPS_DATA', os.path.dirname(os.path.abspath(__file__)))

def vcs_info(name, version):
    hits = glob.glob(os.path.expanduser(f'~/.cargo/registry/cache/*/{name}-{version}.crate'))
    if not hits: return None
    with tarfile.open(hits[0]) as t:
        try:
            m = t.getmember(f'{name}-{version}/.cargo_vcs_info.json')
            return json.load(t.extractfile(m))
        except KeyError:
            return None

def ls_remote_tags(url):
    try:
        r = subprocess.run(['git', 'ls-remote', '--tags', url], capture_output=True, text=True, timeout=60)
    except subprocess.TimeoutExpired:
        return None
    if r.returncode != 0: return None
    tags = {}
    for l in r.stdout.splitlines():
        sha, ref = l.split('\t', 1)
        ref = ref.strip()
        if ref.endswith('^{}'):
            tags[ref[:-3].replace('refs/tags/', '')] = sha   # the commit of an annotated tag
        elif ref.replace('refs/tags/', '') not in tags:
            tags[ref.replace('refs/tags/', '')] = sha           # a light-weight tag (replaced by the peeled line if any)
    return tags

if __name__ == '__main__':
    s = json.load(open(os.path.join(D, 'set.json')))
    cache_f = os.path.join(D, 'vcs_tags.json')
    tags = json.load(open(cache_f)) if os.path.exists(cache_f) else {}
    out = {}
    for key, v in s.items():
        if not v['source'].startswith('registry+'): continue
        name, version = key.split(' ')
        info = vcs_info(name, version)
        repo = v.get('repository')
        row = {'repository': repo, 'sha1': info and info.get('git', {}).get('sha1'), 'dirty': info and info.get('git', {}).get('dirty'),
               'path_in_vcs': info and info.get('path_in_vcs'), 'tag': None, 'checked': False}
        if info and repo and isinstance(repo, str):
            repo = re.sub(r'/(tree|blob)/.*$', '', repo).removesuffix('.git')
            row['repository'] = repo
            if repo not in tags:
                tags[repo] = ls_remote_tags(repo); time.sleep(1.05)
                json.dump(tags, open(cache_f, 'w'))
            if tags[repo] is not None:
                row['checked'] = True
                short = name.replace('_', '-')
                cands = [f'V{version}', f'V{name}-{version}', f'{name}-V{version}', f'V{short}-{version}',f'{name}-{version}', f'v{name}-{version}', f'{name}_v{version}', version, f'v{version}', f'{name}/{version}', f'{name}/v{version}',
                         f'{name}-v{version}', f'{name}_{version}', f'{name}v{version}', f'v{version.replace(".", "_")}', f'v{version.replace(".", "-")}',
                         f'{short}-{version}', f'v{short}-{version}', f'{short}_v{version}', f'{short}/{version}', f'{short}/v{version}', f'{short}-v{version}']
                for c in cands:
                    if tags[repo].get(c) == row['sha1']:
                        row['tag'] = c; break
                if not row['tag']:
                    # the packed commit is the commit of a tag with a name of its own
                    named = [n for n, sha in tags[repo].items() if sha == row['sha1']]
                    if named: row['tag'] = sorted(named, key=len)[0]
        out[key] = row
    json.dump(out, open(os.path.join(D, 'vcs.json'), 'w'), indent=0, sort_keys=True)
    c = collections.Counter('at a tag' if r['tag'] else 'no tag' if r['checked'] else 'not checked' for r in out.values())
    print(len(out), dict(c), 'packed from a dirty tree:', sorted(k for k, r in out.items() if r['dirty']))
    print('repositories:', len(tags), 'not reachable:', [k for k, v in tags.items() if v is None][:20])
