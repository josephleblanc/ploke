"""Count the word `unsafe` in Rust source as a token, not as text: comments and string literals are left out.

    python3 unsafe_text.py            # writes unsafe_text.json: for each package (name version) in set.json

A lexer only: it does not know `#[cfg]`, so code for other systems and for tests is counted too. It is the upper bound
beside the count by rustc (unsafe_rustc.json), which has only what the build of this computer compiles.
"""
import json, os, re
D = os.environ.get('DEPS_DATA', os.path.dirname(os.path.abspath(__file__)))
IDENT = re.compile(r'[\w]\w*')  # ASCII is enough here: the word sought is `unsafe`
RAW = re.compile(r'(br|r|b)(#*)"')  # the start of a raw or byte string
CHAR = re.compile(r"'(\\.[^']*|\\u\{[0-9a-fA-F]+\}|[^\\'])'")
NUMBER = re.compile(r"0[xob][0-9a-fA-F_]+|[\d_]+(\.[\d_]+)?([eE][+-]?[\d_]+)?")


def lex(src):
    """Yield the identifier tokens of a Rust file."""
    i, n = 0, len(src)
    while i < n:
        c = src[i]
        if src.startswith('//', i):
            j = src.find('\n', i); i = n if j < 0 else j
        elif src.startswith('/*', i):
            depth, i = 1, i + 2
            while i < n and depth:
                if src.startswith('/*', i): depth += 1; i += 2
                elif src.startswith('*/', i): depth -= 1; i += 2
                else: i += 1
        elif c == '"':
            i += 1
            while i < n and src[i] != '"':
                i += 2 if src[i] == '\\' else 1
            i += 1
            yield '"'
        elif c == "'":
            m = CHAR.match(src, i)
            if m: i = m.end()        # a character
            else: i += 1             # a lifetime; the word after it is an identifier like any other
        elif c.isdigit():
            m = NUMBER.match(src, i)
            i = m.end() if m else i + 1
        elif c.isalpha() or c == '_':
            m = RAW.match(src, i)
            if m:                            # r", r#", br", br#", b"
                end = '"' if not m.group(2) else '"' + m.group(2)
                k = src.find(end, m.end())
                i = n if k < 0 else k + len(end)
                yield '"'
            elif src.startswith('r#', i) and (m2 := IDENT.match(src, i + 2)):
                yield m2.group(0); i = m2.end()   # a raw identifier such as r#type
            else:
                m3 = IDENT.match(src, i)
                yield m3.group(0); i = m3.end()
        else:
            i += 1


def count_dir(root, suffix='.rs'):
    """The tokens `unsafe`, and `extern "..."` blocks (a link to C; not `unsafe` for rustc before edition 2024)."""
    total = 0; files = 0; externs = 0
    for r, _, fs in os.walk(root):
        for f in fs:
            if f.endswith(suffix):
                files += 1
                toks = list(lex(open(os.path.join(r, f), errors='replace').read()))
                total += sum(1 for x in toks if x == 'unsafe')
                externs += sum(1 for a, b in zip(toks, toks[1:]) if a == 'extern' and b == '"')
    return total, files, externs


def native(root):
    """Files of C, C++ or assembly in the package."""
    c = {'.c': 0, '.h': 0, '.cc': 0, '.cpp': 0, '.cxx': 0, '.hpp': 0, '.S': 0, '.asm': 0}
    for r, _, fs in os.walk(root):
        for f in fs:
            e = os.path.splitext(f)[1]
            if e in c: c[e] += 1
    return c


if __name__ == '__main__':
    s = json.load(open(os.path.join(D, 'set.json')))
    out = {}
    for key, v in s.items():
        root = os.path.dirname(v['manifest_path'])
        u, files, externs = count_dir(root)
        out[key] = {'unsafe_text': u, 'rs_files': files, 'extern_blocks': externs, 'native': native(root)}
    json.dump(out, open(os.path.join(D, 'unsafe_text.json'), 'w'), indent=0)
    print(len(out), 'packages;', sum(1 for v in out.values() if v['unsafe_text']), 'with the token unsafe;',
          sum(v['unsafe_text'] for v in out.values()), 'tokens')
