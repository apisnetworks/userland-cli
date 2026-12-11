#!/usr/bin/env python3
"""Inputs for the parity tests.

    corpus.py args    NUL-separated command-line arguments
    corpus.py values  one JSON value per line (API results to format)
    corpus.py yaml    one JSON value per line, chosen to try a YAML writer:
                      text that needs quoting or escaping, at every depth

Deterministic: the random part uses a fixed seed.
"""
import json, random, sys

ARGS = [
    # scalars
    "", "hello", "hello world", " lead", "trail ", "12", "-7", "+3", "007", "1.50", ".5", "5.", "1e3", "1E-2", "1.5e3",
    "99999999999999999999", "-99999999999999999999", "9223372036854775807", "9223372036854775808", "1e30", "-1e30",
    "0x1A", "1_000", "1,5", "--5", "-", ".", "e5", "1e", "0", "-0", "0.0", "-0.0", " 5", "5 ", " 5 ", "\t5", "5\n",
    "null", "None", "NULL", "none", "Null", "true", "TRUE", "True", "false", "FALSE", "tRuE", "nul", "truee",
    "/var/www/html", "user@example.com", "a:b", "a,b", "a=b", "http://example.com/a?b=c&d=e", "12:30:00",
    "h\u00e9llo w\u00f6rld", "\u65e5\u672c\u8a9e", "emoji \U0001F600", "tab\there", "back\\slash", "trail\\",
    "\\", "\\\\", "\\[", "a\\[b\\]", "\\'", "\\n",
    # quoting
    "'null'", '"null"', "'12'", '"true"', "''", '""', "'", '"', "'a", "a'", "'a'b", "a'b'", "'a''b'", "\"a'b\"",
    "'[a,b]'", "'a b'", "' '", "'\\''", "it's", "say \"hi\"", "'unterminated",
    # lists
    "[]", "[a]", "[a,b]", "[a, b]", "[ a , b ]", "[/tmp/a, /tmp/b]", "[1,2,3]", "[1, 2.5, x, null, true, false]",
    "[a,]", "[,a]", "[,]", "[,,]", "[a,,b]", "[[a]]", "[[1,2],[3]]", "[[],[]]", "[a,[b,[c,[d]]]]", "[[a],b]", "[a b]",
    "['a b', \"c,d\"]", "[a\\,b,c]", "['a,b',c]", "[a\\]b]", "[a\\[b]", "['[x]']", "[null]", "['null']", "[ ]",
    # hashes
    "[imap:1,smtp:1]", "[a:b]", "[a:b,c:d]", "[a: b, c: d]", "[ a : b ]", "[a:1,b:2.5,c:null,d:true,e:'5']",
    "[a:[b:c]]", "[a:[1,2],b:[c:[d:e]]]", "[a:[],b:x]", "[a:b,c]", "[a,b:c]", "[a,b:c,d]", "[x:y,z]",
    "[ssl:true,email:admin@example.com]", "[siteinfo.domain:example.com,siteinfo.admin_user:bob]",
    "[k:'v 1',k2:\"v,2\"]", "[k:v\\,w,x:y]", "[a:]", "[:a]", "[:]", "[a::b]", "[a:b:c]", "[a:b:c,d]", "[12:30:00]",
    "[t:12:30:00]", "[url:'http://x/y']", "[url:\"http://x/y\",n:1]", "[url:http://x/y]", "[a:'b:c',d:e]",
    "[0:a]", "[0:a,b]", "[1:a,b]", "[5:a,b]", "[5:a,2:b,c]", "[05:a]", "[1.5:a]", "[true:a]", "[null:a]", "[-3:a,b]",
    "['k':v]", "[' k':v]", "[ k:v]", "[a:b,a:c]", "[a:1,b:[x,y],c:3]", "[a:[x:1],b:[y:2]]",
    "[0:[x]y]", "[a:[x]y]", "[a:x[y]]", "[a:b c]", "[a b:c]",
    # brackets in odd places
    "foo[bar]", "x [a]", "[a] tail", "[a]b", "a[", "]", "[", "[[", "[a", "[a,b", "[a:b", "[a:b:c", "[5", "[null",
    "[a]]", "]a[", "a]b", "[a][b]", "[a] [b]", "[a],[b]", "x:[a]", "x,[a]", "x:y", "[a\\", "[\\", "\\[a]",
    "[\"a]", "['a,b]", "[a:'b]", "'[a", "[a]'", "a [b:c] d", " [a]", "[a] ", "[ [a] ]", "[a ,[b] ]",
]

ALPHABET = ["[", "]", ":", ",", " ", "'", '"', "\\", "a", "b", "0", "1", "5", ".", "-", "e", "null", "true", "x y", "[a", "b]", ":c", ",d"]


def args():
    rnd = random.Random(20260318)
    out = list(ARGS)
    for _ in range(40000):
        out.append("".join(rnd.choice(ALPHABET) for _ in range(rnd.randint(1, 9))))
    # balanced, realistic-looking structures
    words = ["a", "bc", "k1", "v 1", "10", "2.5", "null", "true", "x/y", "'q,r'", "\"s:t\"", "u\\,v", "é"]

    def node(depth):
        kind = rnd.random()
        if depth > 3 or kind < 0.5:
            return rnd.choice(words)
        items = []
        hash_ = rnd.random() < 0.5
        for _ in range(rnd.randint(0, 4)):
            v = node(depth + 1)
            items.append("%s:%s" % (rnd.choice(words[:3]) + str(rnd.randint(0, 9)), v) if hash_ else v)
        return "[" + rnd.choice([",", ", "]).join(items) + "]"

    for _ in range(10000):
        out.append(node(0))
    seen, uniq = set(), []
    for a in out:
        if a not in seen and "\0" not in a:
            seen.add(a)
            uniq.append(a)
    return uniq


VALUES = [
    None, True, False, 0, 1, -1, 42, 9223372036854775807, 0.5, 1.0, 3.0, -2.25, 1e25, 1e14, 1e15, 1e17, 0.0001, 0.00001,
    123456789012345678.0, 0.1 + 0.2, "", "0", "25 days 10 mins", "it's", "a \"q\"", "x/y", "h\u00e9llo", "multi\nline",
    "\U0001F600", [], {}, [1, 2, 3], ["a", "b"], {"1": "0.04", "5": "0.01", "15": "0.00"}, {"a": 1, "b": {"x": 2}, "c": 3},
    [[1, 2], [3]], {"a": [1, True, None], "b": "x"}, {"k": [], "m": {}}, [None, True, False, 0, "", 1.5],
    {"it's": "o'clock", "sp ace": "v w", "": "empty key"}, {"0": "a", "1": "b"}, {"1": "a", "0": "b"}, {"01": "a"},
    [{"a": 1}, {"b": [2, {"c": 3}]}], {"deep": {"er": {"est": [1, [2, [3]]]}}}, [0.5, 1e25, -0.0, 100.0],
    {"n": None, "t": True, "f": False, "i": 7, "d": 2.5, "s": "str", "l": [1], "o": {"z": 1}},
    "trailing newline\n", " ", "(paren)", "$var `cmd`", "a\\b", [[]], [[], []], {"a": {}}, [""], ["'"],
]


def values():
    rnd = random.Random(7)
    scalars = [None, True, False, 0, 7, -3, 1.5, 2.0, 1e20, "", "s", "a b", "it's", "x/y", "é", "0", "1"]

    def node(depth):
        k = rnd.random()
        if depth > 3 or k < 0.45:
            return rnd.choice(scalars)
        if k < 0.7:
            return [node(depth + 1) for _ in range(rnd.randint(0, 4))]
        keys = ["a", "b", "k 1", "0", "1", "2", "10", "x'y", ""]
        return {rnd.choice(keys): node(depth + 1) for _ in range(rnd.randint(0, 4))}

    return list(VALUES) + [node(0) for _ in range(5000)]


YAML_STRINGS = [
    "", " ", "a", "a b", " lead", "trail ", "null", "Null", "NULL", "~", "true", "True", "false", "y", "Y", "n", "yes", "No",
    "on", "OFF", ".inf", ".Inf", "-.inf", ".nan", "...", "..", "12", "-7", "+3", "007", "1.50", ".5", "5.", "1e3", "1E-2",
    "0x1A", "0x", "0X1A", "0o17", "0o8", "+0o7", "1_000", "_1", "1_", "1_0.0_1", "1.2.3", "-", "--", "-a", "a-", "?", "?a",
    "a?", "|", "|a", ">a", "<a", "=a", "a=b", "!a", "%a", "@a", "`a", "a`", "a:b", "a: b", ":a", "a:", "{a}", "a{", "[a]",
    "a]", "a,b", "a&b", "&a", "*a", "a*", "#a", "a#b", "a #b", "'", "''", "'a'", "it's", "it's \"x\"", "\"", "\"a\"",
    "say \"hi\"", "a\\b", "\\", "tab\there", "multi\nline", "cr\rlf", "\u0000", "a\u0000b", "\u0001", "a\u0007b",
    "\u0008", "\u000b", "\u000c", "\u001b[0m", "\u001f", "\u007f", "\u0085", "\u00a0", "a\u00a0b", "\u2028", "\u2029",
    "\u1680", "a\u2003b", "\u3000x", "\u180e", "a\u180eb", "\ufeff", "\ufeffa", "a\ufeff", "\u00e9", "\u65e5\u672c\u8a9e",
    "\U0001F600", "a\u00adb", "2001-12-14", "2001-1-1", "2001-12-14t21:59:43.10-05:00", "2001-12-14 21:59:43.10 -5",
    "2001-12-14T21:59:43Z", "2001-12-14T21:59", "2001-12", "20011214", "12:30:00", "1 2", "1,5", "1e", "e5", "INF", "NAN",
    "-0", "0.0", " 5", "5 ", "\t5", "5\n", "9223372036854775808", "99999999999999999999", "/var/www/html",
    "user@example.com", "http://example.com/a?b=c&d=e", "key: value", "- item", "!!binary", "<<", "=", "0", "1",
    "Parameter #0 [ <optional> array or NULL $params = Array ]", "admin_collect([array $params,[array $query])",
]
YAML_NUMBERS = [0, 1, -1, 7, 9223372036854775807, 0.5, -2.25, 1e25, 1.5e-7, 1e15, 1e17, 0.1 + 0.2, 100.5, 123456789012345678.0]


def yaml():
    out = [None, True, False, [], {}]
    out += YAML_NUMBERS
    for s in YAML_STRINGS:
        out += [s, [s], [s, s], {"k": s}, {s: 1}, {s: s}, [[s]], {"a": {"b": {s: [s]}}}]
    rnd = random.Random(11)
    scalars = YAML_STRINGS + YAML_NUMBERS + [None, True, False]

    def node(depth):
        k = rnd.random()
        if depth > 4 or k < 0.4:
            return rnd.choice(scalars)
        if k < 0.7:
            return [node(depth + 1) for _ in range(rnd.randint(0, 4))]
        return {rnd.choice(YAML_STRINGS + ["a", "b", "0", "1", "2", "10"]): node(depth + 1) for _ in range(rnd.randint(0, 4))}

    return out + [node(0) for _ in range(4000)]


if __name__ == "__main__":
    which = sys.argv[1] if len(sys.argv) > 1 else ""
    if which == "args":
        sys.stdout.buffer.write(b"".join(a.encode("utf-8") + b"\0" for a in args()))
        # a few byte strings that are not UTF-8
        sys.stdout.buffer.write(b"\xff\xfe\0caf\xe9\0[a:\xc3]\0")
    elif which == "values":
        for v in values():
            print(json.dumps(v, ensure_ascii=False))
    elif which == "yaml":
        for v in yaml():
            print(json.dumps(v, ensure_ascii=True))
    else:
        sys.exit(__doc__)
