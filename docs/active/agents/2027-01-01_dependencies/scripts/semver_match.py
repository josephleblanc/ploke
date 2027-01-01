"""Does a version satisfy a requirement? A port of the `semver` crate 1.0.28 (src/eval.rs), which cargo-vet and
RustSec's tools use, so that the answer is theirs.

    python3 semver_match.py                       # the examples of the crate's documentation
    matches("1.0.100", ">=1.0.0, <1.0.101")   -> True
"""
import re

def parse(v):
    """(major, minor, patch, prerelease): the prerelease as a tuple of identifiers, numeric ones as (0, n), else (1, text)."""
    v = v.strip().split('+')[0]
    core, _, pre = v.partition('-')
    n = [int(x) for x in core.split('.')] + [0, 0, 0]
    pre = tuple((0, int(x)) if x.isdigit() else (1, x) for x in pre.split('.')) if pre else ()
    return (n[0], n[1], n[2], pre)

def pre_lt(a, b):
    """a < b for prereleases of the same major.minor.patch (semver 2)."""
    if a == b or not a: return False          # equal, or a is the release itself
    if not b: return True                     # b is the release, a a prerelease of it
    for x, y in zip(a, b):
        if x != y:
            return x < y                      # numeric (0, n) sorts before alphanumeric (1, text); text by ASCII
    return len(a) < len(b)

def comparator(c, v):
    m = re.fullmatch(r'\s*(=|>|>=|<|<=|\^|~)?\s*([\w.*+-]*)\s*', c)
    if not m: raise ValueError('bad comparator: ' + c)
    op, w = m.group(1) or '=', m.group(2)
    if w in ('*', '', 'x', 'X'): return True
    wm = re.fullmatch(r'(\d+)(?:\.(\d+|\*|x|X))?(?:\.(\d+|\*|x|X))?(?:-([\w.-]+))?(?:\+[\w.-]+)?', w)
    if not wm: raise ValueError('bad version in comparator: ' + c)
    none = lambda x: None if x is None or x in ('*', 'x', 'X') else int(x)
    major, minor, patch = int(wm.group(1)), none(wm.group(2)), none(wm.group(3))
    pre = tuple((0, int(x)) if x.isdigit() else (1, x) for x in wm.group(4).split('.')) if wm.group(4) else ()
    def exact():
        if v[0] != major: return False
        if minor is not None and v[1] != minor: return False
        if patch is not None and v[2] != patch: return False
        return v[3] == pre
    def greater():
        if v[0] != major: return v[0] > major
        if minor is None: return False
        if v[1] != minor: return v[1] > minor
        if patch is None: return False
        if v[2] != patch: return v[2] > patch
        return pre_lt(pre, v[3])
    def less():
        if v[0] != major: return v[0] < major
        if minor is None: return False
        if v[1] != minor: return v[1] < minor
        if patch is None: return False
        if v[2] != patch: return v[2] < patch
        return pre_lt(v[3], pre)
    if op == '=': return exact()
    if op == '>': return greater()
    if op == '>=': return exact() or greater()
    if op == '<': return less()
    if op == '<=': return exact() or less()
    if op == '~':
        if v[0] != major: return False
        if minor is not None and v[1] != minor: return False
        if patch is not None and v[2] != patch: return v[2] > patch
        return not pre_lt(v[3], pre)
    if op == '^':
        if v[0] != major: return False
        if minor is None: return True
        if patch is None: return v[1] >= minor if major > 0 else v[1] == minor
        if major > 0:
            if v[1] != minor: return v[1] > minor
            if v[2] != patch: return v[2] > patch
        elif minor > 0:
            if v[1] != minor: return False
            if v[2] != patch: return v[2] > patch
        elif v[1] != minor or v[2] != patch:
            return False
        return not pre_lt(v[3], pre)
    raise ValueError(op)

def matches(version, req):
    """`semver::VersionReq::matches`: every comparator must match; a prerelease needs a comparator with the same
    major.minor.patch that has a prerelease too."""
    v = parse(version)
    cs = [c for c in req.split(',') if c.strip()]
    if not cs or not all(comparator(c, v) for c in cs): return not cs
    if not v[3]: return True
    for c in cs:
        m = re.fullmatch(r'\s*(=|>|>=|<|<=|\^|~)?\s*(\d+)\.(\d+)\.(\d+)-([\w.-]+)', c)
        if m and (int(m.group(2)), int(m.group(3)), int(m.group(4))) == v[:3]: return True
    return False

if __name__ == '__main__':
    # the examples in the documentation of `semver::Comparator`, and the forms that matter here
    cases = [('1.2.3', '1.2.3', True), ('1.2.3', '1.2', True), ('1.2.99', '1.2', True), ('1.5.0', '1.*', True), ('2.0.0', '1.*', False),
             ('1.2.3', '>=1.2.3', True), ('2.0.0', '>=1.2.3', True), ('1.2.2', '>=1.2.3', False), ('1.2.4', '>1.2.3', True), ('1.2.3', '>1.2.3', False),
             ('1.2.2', '<1.2.3', True), ('1.2.3', '<1.2.3', False), ('1.2.3-alpha', '<1.2.3', False), ('1.2.3-alpha', '<1.2.3-beta', True),
             ('1.2.3', '<1.2.3-0', False), ('1.2.4', '<1.2.3-0', False), ('1.2.3', '<=1.2.3', True), ('1.3.0', '<=1.2.3', False),
             ('1.2.3', '^1.2.3', True), ('1.9.9', '^1.2.3', True), ('2.0.0', '^1.2.3', False), ('1.2.3', '~1.2.3', True), ('1.2.9', '~1.2.3', True),
             ('1.3.0', '~1.2.3', False), ('1.2.0', '~1.2', True), ('1.9.0', '~1', True), ('2.0.0', '~1', False), ('0.1.4', '^0.1.3', True),
             ('0.2.0', '^0.1.3', False), ('0.0.4', '^0.0.3', False), ('0.0.3', '^0.0.3', True), ('1.2.3', '*', True), ('9.9.9', '*', True),
             ('1.0.100', '>=1.0.0, <1.0.101', True), ('1.0.101', '>=1.0.0, <1.0.101', False), ('1.0.0-alpha', '>=1.0.0', False),
             ('1.0.0-alpha', '>=1.0.0-alpha', True), ('1.0.0-alpha.1', '>=1.0.0-alpha', True), ('1.0.0', '>=1.0.0-alpha', True),
             ('0.28.0', '<0.28.0', False), ('0.28.0', '>=0.28', True), ('0.28.1', '^0.28', True), ('1.0.0+build', '=1.0.0', True),
             ('0.38.44', '>=0.30, <0.39', True), ('1.0.0-rc.1', '>=1.0.0-0, <2.0.0', True)]
    bad = [(v, r, e) for v, r, e in cases if matches(v, r) != e]
    print(len(cases), 'cases;', len(bad), 'wrong', bad)
