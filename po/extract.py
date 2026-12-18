#!/usr/bin/env python3
"""Writes po/blendhub.pot from the tr(), trf() and trn() calls in the Rust sources.

Run from the project folder: python3 po/extract.py
"""
import pathlib
import re

ROOT = pathlib.Path(__file__).resolve().parent.parent
CALL = re.compile(r'\b(tr|trf|trn)\(\s*"((?:[^"\\]|\\.)*)"(?:\s*,\s*"((?:[^"\\]|\\.)*)")?')


def unescape(s):
    return s.encode().decode('unicode_escape').encode('latin-1').decode('utf-8')


def po_string(s):
    s = s.replace('\\', '\\\\').replace('"', '\\"').replace('\n', '\\n')
    return f'"{s}"'


def main():
    found = {}
    order = []
    for path in sorted(ROOT.glob('crates/*/src/**/*.rs')):
        text = path.read_text()
        cut = text.find('#[cfg(test)]')
        if cut >= 0:
            text = text[:cut]
        for m in CALL.finditer(text):
            kind, one, many = m.group(1), unescape(m.group(2)), m.group(3)
            if kind == 'trn' and many is None:
                continue
            key = (one, unescape(many) if kind == 'trn' else None)
            line = text.count('\n', 0, m.start()) + 1
            if key not in found:
                found[key] = []
                order.append(key)
            found[key].append(f'{path.relative_to(ROOT)}:{line}')
    out = [
        '# Blendhub translations.',
        '# This file is distributed under the same license as Blendhub (GPL-3.0-or-later).',
        '#',
        '#, fuzzy',
        'msgid ""',
        'msgstr ""',
        '"Project-Id-Version: blendhub\\n"',
        '"Content-Type: text/plain; charset=UTF-8\\n"',
        '"Content-Transfer-Encoding: 8bit\\n"',
        '',
    ]
    for one, many in order:
        if '{0}' in one:
            out.append('#. {0}, {1} and so on are filled in by Blendhub. Keep them, in any order.')
        if any(re.fullmatch(r'[^\W_]*_[^\W_]+', w) for w in one.split()):
            out.append('#. The letter after _ is the keyboard shortcut.')
        out.append('#: ' + ' '.join(found[(one, many)]))
        out.append('msgid ' + po_string(one))
        if many is None:
            out.append('msgstr ""')
        else:
            out.append('msgid_plural ' + po_string(many))
            out.append('msgstr[0] ""')
            out.append('msgstr[1] ""')
        out.append('')
    (ROOT / 'po' / 'blendhub.pot').write_text('\n'.join(out))
    print(f'{len(order)} texts')


main()
