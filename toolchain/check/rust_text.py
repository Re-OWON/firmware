"""Rust text helpers of code_gate.py: the comment, string and character-literal tokens, the masked text, brace pairs and
the functions with their line ranges and parameter counts, the attributes of an item, the test functions. Text checks, not a parser of the language.
Reads: only the text it is given (no file, no environment). Writes: nothing. Imported by code_gate.py (no entry point, no exit code)."""
import bisect
import re

RS_TOKEN = re.compile(r'//[^\n]*|/\*|(?<![\w])b?r(#*)"|b?"(?:\\.|[^"\\])*"|\'(?:\\(?:x[0-9a-fA-F]{2}|u\{[^}]*\}|[^\n])|[^\\\'\n])\'', re.S)


def rust_tokens(text):
    """(start, end, text) of every comment, string and character literal of TEXT, in order (a block comment nests)."""
    pos = 0
    while m := RS_TOKEN.search(text, pos):
        end = m.end()
        if m.group(0) == '/*':
            depth = 1
            while depth and (step := re.compile(r'/\*|\*/').search(text, end)):
                depth, end = depth + (1 if step.group(0) == '/*' else -1), step.end()
            end = end if depth == 0 else len(text)
        elif m.group(1) is not None:       # raw string: closed by a quote and its #s
            close = text.find('"' + m.group(1), end)
            end = len(text) if close < 0 else close + 1 + len(m.group(1))
        yield m.start(), end, text[m.start():end]
        pos = end


def mask_rust(text):
    """TEXT with comments, strings and character literals replaced by spaces (newlines and length kept)."""
    out, pos = [], 0
    for start, end, token in rust_tokens(text):
        out += [text[pos:start], re.sub(r'[^\n]', ' ', token)]
        pos = end
    return ''.join(out) + text[pos:]


def brace_map(masked):
    stack, pair = [], {}
    for m in re.finditer(r'[{}]', masked):
        if m.group(0) == '{':
            stack.append(m.start())
        elif stack:
            pair[stack.pop()] = m.start()
    return pair


def split_params(s, i):
    """The parameter texts of the list opened at s[i] == '(' and the index of its closing ')'. Commas inside <..>, (..), [..]
    and {..} do not split; a `->` does not close an angle."""
    depth = angle = 0
    segs, start = [], i + 1
    for j in range(i, len(s)):
        c = s[j]
        if c in '([{':
            depth += 1
        elif c in ')]}':
            depth -= 1
            if depth == 0:
                return segs + [s[start:j]], j
        elif depth == 1 and c == '<':
            angle += 1
        elif depth == 1 and c == '>' and angle and s[j - 1] not in '-=':
            angle -= 1
        elif depth == 1 and c == ',' and angle == 0:
            segs.append(s[start:j])
            start = j + 1
    return segs, len(s)


RECEIVER = re.compile(r"^\s*(?:&\s*(?:'\w+\s*)?)?(?:mut\s+)?self\b")


def skip_generics(s, i):
    angle = 0
    for j in range(i, len(s)):
        if s[j] == '<':
            angle += 1
        elif s[j] == '>' and s[j - 1] not in '-=':
            angle -= 1
            if angle == 0:
                return j + 1
    return len(s)


def body_start(s, i):
    """Index of the `{` of the body after the parameter list ending at i, or None for a declaration ending in `;`."""
    depth = 0
    for j in range(i, len(s)):
        c = s[j]
        if c in '([':
            depth += 1
        elif c in ')]':
            depth -= 1
        elif depth == 0 and c == ';':
            return None
        elif depth == 0 and c == '{':
            return j
    return None


def rust_functions(text):
    """[(name, first line, last line, parameters)] of every `fn` with a body; the receiver is not a parameter."""
    masked = mask_rust(text)
    pair = brace_map(masked)
    nl = [m.start() for m in re.finditer('\n', masked)]
    line = lambda k: bisect.bisect_right(nl, k) + 1
    found = []
    for m in re.finditer(r'\bfn\s+([A-Za-z_]\w*)', masked):
        i = m.end()
        while masked[i:i + 1].isspace():
            i += 1
        if masked[i:i + 1] == '<':
            i = skip_generics(masked, i)
            while masked[i:i + 1].isspace():
                i += 1
        if masked[i:i + 1] != '(':
            continue
        segs, close = split_params(masked, i)
        b = body_start(masked, close + 1)
        if b is None or b not in pair:
            continue
        n = sum(1 for p in segs if p.strip() and not RECEIVER.match(p))
        found.append((m.group(1), line(m.start()), line(pair[b]), n))
    return found, masked, pair, line


def attributes_of(text, m):
    """The attribute lines that belong to the item of the match M: its own line and the attribute lines directly above."""
    lines = text[:m.end()].split('\n')
    out = [lines.pop()]
    while lines and lines[-1].lstrip().startswith('#['):
        out.append(lines.pop())
    return '\n'.join(out)


# a step id at the start of a function name: the letters of the work steps, then the number
STEP_ID = re.compile(r'(?:d|f|m|t|uib)[0-9]|s[0-9]+_')
TEST_ATTRIBUTE = re.compile(r'#\[\s*(?:\w+\s*::\s*)*test\s*\]')
NEXT_ATTRIBUTE = re.compile(r'\s*#(?=\[)')
FN_NAME = re.compile(r'\s*(?:pub(?:\s*\([^)]*\))?\s+)?(?:(?:const|async|unsafe)\s+)*fn\s+(\w+)')


def test_functions(text):
    """(name, line) of every function under a `#[test]`; further attributes and comments may stand between."""
    masked = mask_rust(text)
    for m in TEST_ATTRIBUTE.finditer(masked):
        i = m.end()
        while more := NEXT_ATTRIBUTE.match(masked, i):
            i = split_params(masked, more.end())[1] + 1
        if fn := FN_NAME.match(masked, i):
            yield fn.group(1), masked.count('\n', 0, fn.start(1)) + 1
