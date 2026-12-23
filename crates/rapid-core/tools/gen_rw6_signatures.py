"""Generate crates/rapid-core/src/target/rw6_signatures.rs from the Syntax
blocks of the RobotWare 6 instructions manual.

Usage: python -I gen_rw6_signatures.py <manual-text.txt> <out.rs> [--tsv <review.tsv>]

The input is the text extract_pdf_text.py writes for 3HAC050917-001 rev AC.
Every instruction (chapter 1) and function (chapter 2) section of that manual
ends with a formal "Syntax" block, for example (p. 264):

    Incr
    [ Name ':=' ] < variable or persistent (INOUT) of num >
    | [ Dname' :=' ] < variable or persistent (INOUT) of dnum >' ;'

and opens its "Arguments" heading with a short form of the same list, for
example (p. 462):

    MoveL [\\Conc] ToPoint [\\ID] Speed [\\V] | [ \\T] Zone [\\Z] [\\Inpos]
    Tool [\\WObj] [\\Corr] [\\TLoad] [\\FollowConveyor ]

followed by one entry per argument with its `Data type:`.

This script reads each Syntax block into a parameter list and holds it against
the Arguments list. A section gives a table row only when its block parses
completely, the two agree on the number, order, optionality and data type of
the parameters, and every argument the list describes is one of them;
anything else is skipped and listed, so that builtin keeps its arguments
unjudged. Where only a spelling differs, both names are kept; an
alternative ('|') between optional parameters counts only where both print
it. Three hand tables (OVERRIDES, NO_ROW, UNCLEAR_MODES) hold what reading the
pages settled. `--tsv` writes every block with its page, its result and the
repairs applied, for review against the PDF (README.md).
"""

import re
import sys
from dataclasses import dataclass

MANUAL = "3HAC050917-001 rev AC"

KINDS = {"1": "Instruction", "2": "Function"}

# Hand corrections: (section name, kind) -> {"page": the Syntax block's page,
# "reason": why, "syntax": the block to read in place of the manual's, in the
# manual's own notation}. A corrected block is not held against the Arguments
# line. Every entry is checked against the PDF by hand; the reason says what
# was compared. A palette instruction (M5) that has no generated row gets its
# entry here as well.
OVERRIDES: dict[tuple[str, str], dict[str, object]] = {}

# Sections that get no row although block and Arguments list agree, because
# an example of the manual itself contradicts them and the pages do not say
# which is right: (section name, kind) -> {"page": the Syntax block's page,
# "reason": what was read}. Found by running the manual's own examples
# through the checker (manual_examples.py, see the README).
NO_ROW: dict[tuple[str, str], dict[str, object]] = {
    ("CopyRawBytes", "Instruction"): {
        "page": 173,
        "reason": "Example 1 on p. 172 passes five positional arguments ('CopyRawBytes "
        "from_raw_data, 1, to_raw_data, 3, RawBytesLen(from_raw_data);'); the block and the "
        "Arguments list have four required parameters and \\NoOfBytes",
    },
    ("WaitLoad", "Instruction"): {
        "page": 1067,
        "reason": "an example on p. 1066 writes '\\File:='; the block and the Arguments list "
        "have \\UnloadFile",
    },
    ("StrFormat", "Function"): {
        "page": 1498,
        "reason": "the examples on p. 1498 use \\Remaining and \\SmartTruncate; neither the "
        "block nor the Arguments list (p. 1497) has them",
    },
}

# Parameters whose access mode is not judged although the block prints one,
# because an example of the manual passes a literal where the block says
# VAR: (section name, kind, parameter) -> {"page": the example's page,
# "reason": what was read}. Found the same way as NO_ROW.
UNCLEAR_MODES: dict[tuple[str, str, str], dict[str, object]] = {
    ("MovePnP", "Instruction", "PnPTriggOption"): {
        "page": 495,
        "reason": "the example passes '\\PnPTriggOption:=3'; the block (p. 496) prints "
        "'variable (VAR) of num'",
    },
    ("ResetAxisDistance", "Instruction", "AxisNo"): {
        "page": 615,
        "reason": "the examples pass 'ResetAxisDistance Track, 1;'; the block (p. 616) prints "
        "'variable (VAR) of num'",
    },
    ("ResetAxisMoveTime", "Instruction", "AxisNo"): {
        "page": 617,
        "reason": "the examples pass 'ResetAxisMoveTime Track, 1;'; the block (p. 617) prints "
        "'variable (VAR) of num'",
    },
    ("GetAxisDistance", "Function", "AxisNo"): {
        "page": 1287,
        "reason": "the example passes 'GetAxisDistance(Track,1)'; the block (p. 1288) prints "
        "'variable (VAR) of num'",
    },
    ("GetAxisMoveTime", "Function", "AxisNo"): {
        "page": 1289,
        "reason": "the example passes 'GetAxisMoveTime(Track,1)'; the block (p. 1289) prints "
        "'variable (VAR) of num'",
    },
}

# A description may name a placeholder where the block names the type.
# "signalxx" stands for any signal type (AliasIO p. 39: "Data type:
# signalxx" beside "<variable (VAR) of anytype>").
DESCRIBED_AS = {"signalxx": "anytype"}

FOOTER = re.compile(
    r"^(\d+ )?Technical reference manual - RAPID Instructions, Functions and Data types( \d+)?$"
)
CHAPTER = re.compile(r"^(?P<num>[123]) (Instructions|Functions|Data ?types)$")
HEADER = re.compile(r"^(?P<sec>[123]\.\d+) (?P<name>[A-Za-z_][A-Za-z0-9_]*) - (?P<title>.+)$")
PAGE = re.compile(r"^===== PAGE (\d+) =====$")

# Headings that end a Syntax block, compared with spaces removed (the text
# extraction drops the space in some headings: "Relatedinformation").
STOP_HEADINGS = {
    "relatedinformation",
    "programexecution",
    "limitations",
    "limitation",
    "errorhandling",
    "moreexamples",
    "example",
    "examples",
    "basicexamples",
    "arguments",
    "argument",
    "returnvalue",
    "syntax",
    "description",
    "usage",
}

# The longest Syntax block of the manual has under 60 lines; a block that
# runs further has lost its end.
MAX_BLOCK_LINES = 90

# How many lines under the "Arguments" heading may hold the short form.
ARGUMENT_LINES = 8

TOKEN = re.compile(
    r"""
      (?P<space>\s+)
    | (?P<type><[^<>]*>)
    | '\s*(?P<quoted>\\|:=|=|,|;|\(|\)|\|)\s*'
    | (?P<bare>\\|:=|\[|\]|\|)
    | (?P<name>[A-Za-z_][A-Za-z0-9_]*)
    """,
    re.VERBOSE,
)

SHORT_TOKEN = re.compile(r"\s+|(?P<mark>[\[\]\\|(),])|(?P<name>[A-Za-z_][A-Za-z0-9_]*)")

# An argument's own entry under the Arguments heading: its name, then (maybe
# after a title line) its data type.
DESCRIBED = re.compile(r"^\[?\s*\\?\s*([A-Za-z_][A-Za-z0-9_]*)\s*\]?$")
DATA_TYPE = re.compile(r"^Data ?type ?: ?([A-Za-z_][A-Za-z0-9_]*)$")

# A mode phrase, after normalising spaces, and the SigMode it gives.
MODES = {
    "expression (IN)": "In",
    "expression": "In",
    "variable (VAR)": "Var",
    "persistent (PERS)": "Pers",
    "variable or persistent (INOUT)": "Inout",
    "reference (REF)": "Ref",
    # Phrases whose words and mode letters disagree: the row is kept, the
    # parameter's access mode is not judged.
    "variable (IN)": "Unknown",
    "expression (VAR)": "Unknown",
    "expression (PERS)": "Unknown",
    "persistent (IN)": "Unknown",
    "reference (VAR)": "Unknown",
    "data object": "Unknown",
}

# For array phrases: the words that go with each mode in parentheses.
ARRAY_WORDS = {
    "IN": ({"array"}, {"array", "expression"}),
    "VAR": ({"array"}, {"array", "variable"}),
    "PERS": ({"array"}, {"array", "persistent"}),
    "INOUT": ({"array"}, {"array", "variable", "or", "persistent"}),
}
ARRAY_MODES = {"IN": "In", "VAR": "Var", "PERS": "Pers", "INOUT": "Inout"}


class Skip(Exception):
    """A block that gives no row: a short reason code and the detail."""

    def __init__(self, code: str, detail: str = "") -> None:
        super().__init__(code)
        self.code = code
        self.detail = detail


@dataclass
class Param:
    name: str
    optional: bool
    group: int
    mode: str
    ty: str
    dims: int
    # The spelling the Arguments line uses when it differs; "" otherwise.
    alias: str = ""


@dataclass
class Block:
    section: str
    name: str
    kind: str
    page: int
    lines: list[str]
    # The lines under the section's "Arguments" heading, up to the next
    # heading; None without one.
    arguments: list[str] | None


def read_pages(path: str) -> list[tuple[int, list[str]]]:
    pages: list[tuple[int, list[str]]] = []
    with open(path, encoding="utf-8", errors="replace") as handle:
        for raw in handle:
            line = raw.rstrip("\n")
            marker = PAGE.match(line)
            if marker:
                pages.append((int(marker.group(1)), []))
            elif pages:
                pages[-1][1].append(line)
    return pages


def split_furniture(lines: list[str]) -> tuple[list[str], tuple[str, str, str] | None]:
    """A page's body lines and the section its running header names.

    The extracted text ends each page with its footer and header lines:
    the manual title with the page number, the document id, the copyright
    line, the chapter, the section and the option label. The section is
    (chapter number, section number, name).
    """
    foot = None
    for i, line in enumerate(lines):
        if FOOTER.match(line.strip()):
            foot = i
    if foot is None:
        return lines, None
    section = None
    tail = [line.strip() for line in lines[foot:]]
    for i, line in enumerate(tail[:-1]):
        chapter = CHAPTER.match(line)
        head = HEADER.match(tail[i + 1])
        if chapter and head:
            section = (chapter.group("num"), head.group("sec"), head.group("name"))
            break
    body = lines[:foot]
    while body and body[-1].strip() in ("Continues on next page", ""):
        body.pop()
    return body, section


def collect_blocks(pages: list[tuple[int, list[str]]]) -> tuple[list[Block], int, list[int]]:
    """Every Syntax block of chapters 1 and 2 with its section's Arguments
    lines, the count of chapter 3 blocks left out, and the pages of Syntax
    headings outside any section the running header names in the usual form
    (`<number> <name> - <title>`; the same form manual_index.py reads, so
    the table covers the catalog's sections and no other).
    """
    sections: dict[tuple[str, str, str], list[tuple[int, str]]] = {}
    outside: list[int] = []
    for number, lines in pages:
        body, section = split_furniture(lines)
        if section is None:
            outside.extend(number for line in body if line.strip() == "Syntax")
            continue
        sections.setdefault(section, []).extend((number, line) for line in body)
    blocks: list[Block] = []
    data_type_blocks = 0
    for section, lines in sections.items():
        arguments = None
        for at, (_, line) in enumerate(lines):
            # A few sections print the heading in the singular (ClkRead p. 1226).
            if line.strip() in ("Arguments", "Argument"):
                arguments = []
                for _, text in lines[at + 1 :]:
                    if re.sub(r"\s+", "", text).lower() in STOP_HEADINGS:
                        break
                    arguments.append(text)
                break
        for at, (number, line) in enumerate(lines):
            if line.strip() != "Syntax":
                continue
            if section[0] == "3":
                data_type_blocks += 1
                continue
            block: list[str] = []
            for _, text in lines[at + 1 : at + 1 + MAX_BLOCK_LINES]:
                if re.sub(r"\s+", "", text).lower() in STOP_HEADINGS:
                    break
                block.append(text)
            blocks.append(Block(section[1], section[2], KINDS[section[0]], number, block, arguments))
    return blocks, data_type_blocks, outside


def clean(text: str) -> str:
    """Curly quotes and odd spaces as the plain characters."""
    for odd in "‘’´`":
        text = text.replace(odd, "'")
    return text.replace(" ", " ")


def tokenize(text: str, is_function: bool) -> tuple[list[tuple[str, str]], str]:
    """The block's tokens up to its end mark, and the prose after it.

    An instruction ends at its first ';'; a function at the ')' outside any
    bracket. Tokens are (kind, text) with kind one of name, type, `\\`,
    `:=`, `,`, `;`, `(`, `)`, `|`, `[`, `]`.
    """
    tokens: list[tuple[str, str]] = []
    depth = 0
    at = 0
    end_mark = ")" if is_function else ";"
    while at < len(text):
        match = TOKEN.match(text, at)
        if not match:
            raise Skip("text", text[at : at + 30].strip())
        at = match.end()
        if match.group("space"):
            continue
        if match.group("type"):
            tokens.append(("type", match.group("type")))
            continue
        if match.group("name"):
            tokens.append(("name", match.group("name")))
            continue
        mark = match.group("quoted") or match.group("bare")
        # The manual prints '=' for ':=' in a few blocks (WaitDI p. 1041).
        mark = ":=" if mark == "=" else mark
        if mark == "[":
            depth += 1
        elif mark == "]":
            depth -= 1
        tokens.append((mark, mark))
        if mark == end_mark and depth <= 0:
            return tokens, text[at:].strip()
    raise Skip("no-end", f"no closing '{end_mark}'")


def parse_type(spec: str) -> tuple[str, str, int]:
    """`<expression (IN) of num>` as (SigMode, type, dims)."""
    inner = re.sub(r"\s+", " ", spec[1:-1]).strip()
    match = re.match(r"^(?P<phrase>.*?) ?\bof (?P<ty>[A-Za-z_][A-Za-z0-9_]*)$", inner)
    if not match:
        raise Skip("bare-type", spec)
    phrase = match.group("phrase")
    ty = match.group("ty").lower()
    phrase = re.sub(r"\s*\(\s*([A-Za-z]+)\s*\)", r" (\1)", phrase).strip()
    dims = len(re.findall(r"\{\s*\*\s*\}", phrase))
    if dims == 0:
        mode = MODES.get(phrase)
        if mode is None:
            raise Skip("mode", phrase)
        return mode, ty, 0
    words = re.sub(r"\{\s*\*\s*\}", " ", phrase)
    letters = re.search(r"\(([A-Za-z]+)\)", words)
    names = set(re.sub(r"\([A-Za-z]+\)", " ", words).split())
    if "array" not in names or dims > 3:
        raise Skip("mode", phrase)
    if letters is None:
        # "array variable {*}", "persistent array {*}": the word is the mode.
        rest = names - {"array"}
        if rest == {"variable"}:
            return "Var", ty, dims
        if rest == {"persistent"}:
            return "Pers", ty, dims
        if rest in (set(), {"expression"}):
            return "In", ty, dims
        raise Skip("mode", phrase)
    allowed = ARRAY_WORDS.get(letters.group(1))
    if allowed is None:
        raise Skip("mode", phrase)
    if names in allowed:
        return ARRAY_MODES[letters.group(1)], ty, dims
    if names <= {"array", "expression", "variable", "persistent", "or"}:
        return "Unknown", ty, dims
    raise Skip("mode", phrase)


class Parser:
    """Recursive descent over one block's tokens."""

    def __init__(self, tokens: list[tuple[str, str]], name: str, is_function: bool) -> None:
        self.tokens = tokens
        self.at = 0
        self.name = name
        self.is_function = is_function
        self.params: list[Param] = []
        self.repairs: list[str] = []
        self.join_next = False
        self.next_group = 0

    def peek(self, ahead: int = 0) -> str:
        index = self.at + ahead
        return self.tokens[index][0] if index < len(self.tokens) else "end"

    def found(self) -> str:
        return self.tokens[self.at][1] if self.at < len(self.tokens) else "the end"

    def take(self, kind: str, code: str) -> str:
        if self.peek() != kind:
            raise Skip(code, f"expected {kind!r}, found {self.found()!r}")
        self.at += 1
        return self.tokens[self.at - 1][1]

    def add(self, name: str, optional: bool, mode: str, ty: str, dims: int) -> None:
        if any(p.name.lower() == name.lower() for p in self.params):
            raise Skip("dup-param", name)
        if self.join_next and self.params:
            last = self.params[-1]
            if last.optional != optional:
                raise Skip("mixed-alternative", f"{last.name} | {name}")
            group = last.group
        else:
            group = self.next_group
            self.next_group += 1
        self.join_next = False
        self.params.append(Param(name, optional, group, mode, ty, dims))

    def parse(self) -> None:
        head = self.take("name", "head")
        if head.lower() != self.name.lower():
            raise Skip("head", f"the block starts with {head!r}")
        if self.is_function and self.peek() == "(":
            self.at += 1
        elif self.is_function:
            # StrFormat p. 1498 has no '(' but ends with ')'.
            self.repairs.append("no '(' after the name")
        end_mark = ")" if self.is_function else ";"
        self.items(end_mark)
        self.take(end_mark, "end")
        if self.at != len(self.tokens):
            raise Skip("end", "tokens after the end mark")
        if self.join_next:
            raise Skip("bar", "a '|' with nothing after it")
        if self.next_group > 255:
            raise Skip("too-long", "more than 255 parameter positions")

    def items(self, closer: str) -> None:
        while True:
            kind = self.peek()
            if kind == closer:
                return
            if kind == ",":
                self.at += 1
            elif kind == "|":
                if not self.params:
                    raise Skip("bar", "a '|' before any parameter")
                self.join_next = True
                self.at += 1
            elif kind == "[":
                self.bracket()
            elif kind == "]":
                # "]]" after an optional argument (WaitDI \Header, p. 1040).
                self.repairs.append("dropped a stray ']'")
                self.at += 1
            else:
                code = "req-no-type" if kind == "type" else "shape"
                raise Skip(code, f"unexpected {self.found()!r}")

    def bracket(self) -> None:
        self.take("[", "shape")
        if self.peek() == "[":
            # "[['\'DPos] | ['\' DNeg] ',']" (ISignalAI p. 317): the outer
            # bracket only groups the alternatives with their comma.
            self.repairs.append("flattened a nested bracket")
            self.items("]")
            self.take("]", "shape")
            return
        if self.peek() == "\\":
            self.at += 1
            name = self.take("name", "shape")
            if self.peek() != ":=":
                if self.peek() == ",":
                    self.at += 1
                self.take("]", "shape")
                self.add(name, True, "Switch", "", 0)
                return
            self.at += 1
            if self.peek() == "]" and self.peek(1) == "type":
                # "['\' Z ':='] <expression (IN) of num >" (MoveAbsJ p. 404):
                # the bracket closes before the type it belongs to.
                self.repairs.append(f"\\{name}: took the type printed after its ']'")
                self.at += 1
                mode, ty, dims = parse_type(self.take("type", "shape"))
                self.add(name, True, mode, ty, dims)
                return
            if self.peek() != "type":
                raise Skip("opt-no-type", f"\\{name}")
            mode, ty, dims = parse_type(self.take("type", "shape"))
            if self.peek() == ",":
                self.at += 1
            self.take("]", "shape")
            self.add(name, True, mode, ty, dims)
            return
        name = self.take("name", "shape")
        self.take(":=", "shape")
        self.take("]", "shape")
        if self.peek() != "type":
            raise Skip("req-no-type", name)
        mode, ty, dims = parse_type(self.take("type", "shape"))
        self.add(name, False, mode, ty, dims)


def parse_block(name: str, kind: str, text: str) -> tuple[list[Param], list[str], str]:
    """The block's parameters, the repairs applied and the prose after it."""
    is_function = kind == "Function"
    tokens, prose = tokenize(clean(text), is_function)
    # Nothing follows an instruction's ';'. A function's ')' is followed by
    # "A function with a return value of the data type …" (or a remark on REF
    # parameters). Anything else means the end mark came too early.
    if prose and not (is_function and re.match(r"A (function|REF parameter)\b", prose)):
        raise Skip("trailing", prose[:40])
    parser = Parser(tokens, name, is_function)
    parser.parse()
    return parser.params, parser.repairs, prose


def short_form(lines: list[str], expect: int) -> list[tuple[str, bool, bool]]:
    """The parameter list of a section's Arguments line as (name, optional,
    alternative of the one before).

    The first word is the builtin's name. The list ends at a ')', at any
    other character, at a name it already holds (the first description
    repeats a parameter) and, once it holds `expect` parameters, at a plain
    word (prose after the form is not told from a further required
    parameter; a further `[\\Optional]` is still read).
    """
    text = clean(" ".join(lines))
    at = 0
    seen: list[tuple[str, bool, bool]] = []
    backslash = False
    bar = False
    depth = 0
    first = True
    while at < len(text):
        match = SHORT_TOKEN.match(text, at)
        if not match:
            break
        at = match.end()
        mark = match.group("mark")
        word = match.group("name")
        if mark == "\\":
            backslash = True
        elif mark == "|":
            bar = True
        elif mark == "[":
            depth += 1
        elif mark == "]":
            depth -= 1
        elif mark == ")":
            break
        elif word:
            if first:
                first = False
                continue
            optional = backslash or depth > 0
            if any(entry[0].lower() == word.lower() for entry in seen):
                break
            if len(seen) >= expect and not optional:
                break
            seen.append((word, optional, bar and bool(seen)))
            backslash = False
            bar = False
    return seen


def described_entries(lines: list[str]) -> list[tuple[list[str], str]]:
    """The argument descriptions as (names the entry may carry, data type).

    Under the Arguments heading each argument has its own entry: the name
    (`[ \\Conc ]` or `ToPoint`), sometimes a title line (`Concurrent`), then
    `Data type: switch`. A title of one word reads like a name, so both
    lines before a `Data type:` line count: the line right above first,
    then the one above it. An entry whose name line has another shape
    (`[ \\Str1 ] ... [ \\Str5 ]`, ReadErrData p. 596) has no names.
    """
    entries: list[tuple[list[str], str]] = []
    for at, line in enumerate(lines):
        data_type = DATA_TYPE.match(clean(line).strip())
        if not data_type:
            continue
        names = []
        for back in (1, 2):
            if at - back < 0:
                break
            name = DESCRIBED.match(clean(lines[at - back]).strip())
            if name:
                names.append(name.group(1))
        described = data_type.group(1).lower()
        entries.append((names, DESCRIBED_AS.get(described, described)))
    return entries


def described_types(entries: list[tuple[list[str], str]]) -> dict[str, set[str]]:
    """The data types the argument descriptions give, by lower-cased name.

    Both lines an entry may take its name from count, so a name may collect
    a type that is not its own, never lose its own.
    """
    found: dict[str, set[str]] = {}
    for names, described in entries:
        for name in names:
            found.setdefault(name.lower(), set()).add(described)
    return found


def stands_for_numbered(name: str, known: set[str]) -> bool:
    """Whether a described name is a placeholder for numbered parameters:
    `TPFKx` beside the block's TPFK1 … TPFK5 (TPReadFK p. 874)."""
    if not name.lower().endswith("x") or len(name) < 2:
        return False
    numbered = re.compile(re.escape(name[:-1].lower()) + r"\d+")
    return any(numbered.fullmatch(other) for other in known)


def reconcile(params: list[Param], arguments: list[str] | None) -> list[str]:
    """Hold a parsed block against its section's Arguments list.

    Raises `Skip` where the block and the short form disagree on the
    number, order or optionality of the parameters or on an alternative
    between required ones, and where a parameter's description gives it
    another data type than the block (a switch against a value included),
    and where a description with its own `Data type:` line names a
    parameter that neither the block nor the short form has (CapAPTrSetupAO:
    `\\MaxIncrCorr` in both on pp. 88-89, `MaxIncCorr` in its entry and in
    the prose; the pages do not say which spelling the controller takes).
    Records a differing spelling as the parameter's alias and drops an
    alternative between optional parameters that only one of the two
    prints. Returns notes for the review dump.
    """
    if arguments is None:
        if params:
            raise Skip("no-arguments-line", "the section has no Arguments heading")
        return []
    entries = described_entries(arguments)
    types = described_types(entries)
    for p in params:
        described = types.get(p.name.lower())
        wanted = "switch" if p.mode == "Switch" else p.ty
        if described is not None and wanted not in described:
            raise Skip(
                "arguments-type",
                f"{p.name} is {wanted} in the block, {' or '.join(sorted(described))} "
                "in its description",
            )
    short = short_form(arguments[:ARGUMENT_LINES], len(params))
    shown = " ".join(("\\" if optional else "") + name for name, optional, _ in short)
    if len(short) != len(params) or any(
        p.optional != optional for p, (_, optional, _) in zip(params, short)
    ):
        raise Skip("arguments-shape", f"Arguments line: {shown}")
    notes = []
    block_names = {p.name.lower() for p in params}
    short_names = {name.lower() for name, _, _ in short}
    for p, (name, _, _) in zip(params, short):
        if p.name.lower() == name.lower():
            continue
        if name.lower() in block_names or p.name.lower() in short_names:
            raise Skip("arguments-order", f"Arguments line: {shown}")
        p.alias = name
        notes.append(f"{p.name} is {name} in the Arguments line")
    # The other way round: every description names a parameter of the row.
    # An entry with a title line offers two names (title and name); it is a
    # stranger only when neither is known.
    known = block_names | short_names
    for names, described in entries:
        if not names or any(name.lower() in known for name in names):
            continue
        if any(stands_for_numbered(name, known) for name in names):
            continue
        raise Skip(
            "arguments-name",
            f"the description of {' / '.join(names)} (Data type: {described}) names no "
            "parameter of the block or the Arguments line",
        )
    joined = [False]
    for i in range(1, len(params)):
        in_block = params[i].group == params[i - 1].group
        in_short = short[i][2]
        if in_block != in_short and not params[i].optional:
            raise Skip("arguments-alternatives", f"Arguments line: {shown}")
        if in_block != in_short:
            notes.append(f"'|' before \\{params[i].name} is printed in one place only")
        joined.append(in_block and in_short)
    group = -1
    for p, join in zip(params, joined):
        group += 0 if join else 1
        p.group = group
    return notes


def describe(params: list[Param]) -> str:
    """One line per row for the review dump: `\\Conc; ToPoint:IN robtarget; …`."""
    parts = []
    last_group = -1
    for p in params:
        text = ("\\" if p.optional else "") + p.name
        if p.alias:
            text += f"(={p.alias})"
        if p.mode != "Switch":
            text += f":{p.mode.upper()} {p.ty}{'{*}' * p.dims}"
        parts.append((" | " if p.group == last_group else "; ") + text)
        last_group = p.group
    return "".join(parts)[2:]


HELPERS = """\
/// A required parameter: name, position, access mode, type, dimensions.
const fn req(
    name: &'static str,
    group: u8,
    mode: SigMode,
    ty: &'static str,
    dims: u8,
) -> SignatureParam {
    SignatureParam {
        name,
        alias: "",
        optional: false,
        group,
        mode,
        ty,
        dims,
    }
}

/// An optional parameter (written with `\\`): the same fields.
const fn opt(
    name: &'static str,
    group: u8,
    mode: SigMode,
    ty: &'static str,
    dims: u8,
) -> SignatureParam {
    SignatureParam {
        name,
        alias: "",
        optional: true,
        group,
        mode,
        ty,
        dims,
    }
}

/// `param` with the other spelling the manual's Arguments list gives it.
const fn also(param: SignatureParam, alias: &'static str) -> SignatureParam {
    SignatureParam {
        name: param.name,
        alias,
        optional: param.optional,
        group: param.group,
        mode: param.mode,
        ty: param.ty,
        dims: param.dims,
    }
}

/// One row: name as the manual spells it, lower-cased key, kind, page.
const fn sig(
    name: &'static str,
    key: &'static str,
    kind: BuiltinKind,
    page: u16,
    params: &'static [SignatureParam],
) -> BuiltinSignature {
    BuiltinSignature {
        name,
        key,
        kind,
        page,
        params,
    }
}
"""


def wrapped(prefix: str, items: list[str]) -> list[str]:
    """`items` joined with ", " into comment lines of at most 79 columns."""
    lines = []
    line = prefix
    for i, item in enumerate(items):
        piece = item + ("," if i + 1 < len(items) else ".")
        if len(line) + 1 + len(piece) > 79 and line != prefix:
            lines.append(line + "\n")
            line = prefix
        line += " " + piece
    if line != prefix:
        lines.append(line + "\n")
    return lines


def render(blocks: int, rows: list, skipped: list, outside: list[int]) -> str:
    out = []
    out.append(f"// @generated from the Syntax blocks of {MANUAL}; do not edit by hand.\n")
    out.append("//\n")
    out.append("// Source: *Technical reference manual - RAPID Instructions, Functions and\n")
    out.append(f"// Data types*, {MANUAL} (RobotWare 6.16.04): the formal Syntax\n")
    out.append("// block that ends each instruction and function section, read into a\n")
    out.append("// parameter list and held against the short form under the section's\n")
    out.append("// Arguments heading. `page` is the page the Syntax block starts on.\n")
    out.append("// Regenerate with crates/rapid-core/tools/gen_rw6_signatures.py (see the\n")
    out.append("// README there); its `--tsv` dump lists every block with the repairs\n")
    out.append("// applied.\n")
    out.append("//\n")
    out.append(f"// {blocks} blocks, {len(rows)} rows, {len(skipped)} sections without a row.\n")
    out.append("//\n")
    out.append("// A section has no row when its block does not parse completely, when the\n")
    out.append("// block and the Arguments list disagree on the number, order, optionality\n")
    out.append("// or data type of the parameters, when the list describes an argument\n")
    out.append("// under a name the block lacks, when an example of the manual contradicts\n")
    out.append("// both (the generator's NO_ROW table has the reason), or when the section\n")
    out.append("// has two blocks. Arguments of these builtins are not judged (page of the\n")
    out.append("// block, reason code):\n")
    out.extend(
        wrapped(
            "//  ",
            [
                f"{name} (p. {page}, {code})"
                for name, _kind, page, code in sorted(skipped, key=lambda s: (s[0].lower(), s[1]))
            ],
        )
    )
    if outside:
        out.append("//\n")
        out.append("// Syntax headings on pages whose running header is not `<number> <name> -\n")
        out.append("// <title>` belong to no catalog section and are not read: pages\n")
        out.extend(wrapped("//  ", [str(page) for page in outside]))
    if OVERRIDES:
        out.append("//\n")
        out.append("// Rows read from a hand-corrected block (the generator's OVERRIDES table\n")
        out.append("// has the reason for each):\n")
        out.extend(
            wrapped(
                "//  ",
                [f"{name} (p. {entry['page']})" for (name, _kind), entry in sorted(OVERRIDES.items())],
            )
        )
    if UNCLEAR_MODES:
        out.append("//\n")
        out.append("// Parameters whose mode is `Unknown` although the block prints VAR, because\n")
        out.append("// an example of the manual passes a literal (the generator's UNCLEAR_MODES\n")
        out.append("// table has the page and the reason for each):\n")
        out.extend(wrapped("//  ", [f"{name} {param}" for name, _kind, param in sorted(UNCLEAR_MODES)]))
    out.append("\n")
    out.append("use super::BuiltinKind::{Function, Instruction};\n")
    out.append("use super::SigMode::{In, Inout, Pers, Ref, Switch, Unknown, Var};\n")
    out.append("use super::{BuiltinKind, BuiltinSignature, SigMode, SignatureParam};\n")
    out.append("\n")
    out.append(HELPERS)
    out.append("\n")
    out.append(f"/// The {len(rows)} signatures, sorted by lower-cased name, then kind.\n")
    out.append("#[rustfmt::skip]\n")
    out.append("pub(super) static RW6_SIGNATURES: &[BuiltinSignature] = &[\n")
    for key, kind, name, page, params in rows:
        if not params:
            out.append(f'    sig("{name}", "{key}", {kind}, {page}, &[]),\n')
            continue
        out.append(f'    sig("{name}", "{key}", {kind}, {page}, &[\n')
        for p in params:
            maker = "opt" if p.optional else "req"
            item = f'{maker}("{p.name}", {p.group}, {p.mode}, "{p.ty}", {p.dims})'
            if p.alias:
                item = f'also({item}, "{p.alias}")'
            out.append(f"        {item},\n")
        out.append("    ]),\n")
    out.append("];\n")
    return "".join(out)


def main() -> int:
    args = sys.argv[1:]
    tsv_path = None
    if "--tsv" in args:
        at = args.index("--tsv")
        if at + 1 >= len(args):
            print("--tsv needs a file name", file=sys.stderr)
            return 2
        tsv_path = args[at + 1]
        del args[at : at + 2]
    if len(args) != 2:
        print(
            "usage: gen_rw6_signatures.py <manual-text.txt> <out.rs> [--tsv <review.tsv>]",
            file=sys.stderr,
        )
        return 2
    blocks, data_type_blocks, outside = collect_blocks(read_pages(args[0]))
    if not blocks:
        print("no Syntax block found: is the input the text of the manual?", file=sys.stderr)
        return 1
    per_section: dict[tuple[str, str], int] = {}
    for block in blocks:
        key = (block.name, block.kind)
        per_section[key] = per_section.get(key, 0) + 1
    unused = (set(OVERRIDES) | set(NO_ROW) | {key[:2] for key in UNCLEAR_MODES}) - set(per_section)
    if unused:
        print(f"hand entries for sections that have no Syntax block: {sorted(unused)}", file=sys.stderr)
        return 1
    unclear_used: set[tuple[str, str, str]] = set()

    rows = []
    skipped = []
    review = []
    seen: set[tuple[str, str]] = set()
    for block in blocks:
        text = " ".join(block.lines)
        key = (block.name, block.kind)
        override = OVERRIDES.get(key)
        status = "row"
        notes: list[str] = []
        prose = ""
        params: list[Param] = []
        try:
            if override is not None:
                if key in seen:
                    continue
                if override["page"] != block.page:
                    print(
                        f"the override for {block.name} names p. {override['page']}, "
                        f"its Syntax block is on p. {block.page}",
                        file=sys.stderr,
                    )
                    return 1
                params, notes, prose = parse_block(block.name, block.kind, str(override["syntax"]))
                status = "override"
            elif per_section[key] > 1:
                raise Skip("two-blocks", f"{per_section[key]} Syntax blocks in the section")
            else:
                params, notes, prose = parse_block(block.name, block.kind, text)
                notes += reconcile(params, block.arguments)
                dropped = NO_ROW.get(key)
                if dropped is not None:
                    if dropped["page"] != block.page:
                        print(
                            f"NO_ROW names p. {dropped['page']} for {block.name}, its Syntax "
                            f"block is on p. {block.page}",
                            file=sys.stderr,
                        )
                        return 1
                    raise Skip("contradicted", str(dropped["reason"]))
            for p in params:
                unclear = UNCLEAR_MODES.get((block.name, block.kind, p.name))
                if unclear is None:
                    continue
                if p.mode not in ("Var", "Pers", "Inout"):
                    print(
                        f"UNCLEAR_MODES names {block.name} {p.name}, whose mode is {p.mode}",
                        file=sys.stderr,
                    )
                    return 1
                p.mode = "Unknown"
                unclear_used.add((block.name, block.kind, p.name))
                notes.append(f"mode of {p.name} not judged: {unclear['reason']}")
        except Skip as skip:
            if override is not None:
                print(
                    f"the override for {block.name} does not parse: {skip.code} {skip.detail}",
                    file=sys.stderr,
                )
                return 1
            status = f"skipped:{skip.code}"
            notes.append(skip.detail)
            if key not in seen:
                skipped.append((block.name, block.kind, block.page, skip.code))
        seen.add(key)
        if status in ("row", "override"):
            rows.append((block.name.lower(), block.kind, block.name, block.page, params))
        review.append(
            "\t".join(
                [
                    block.section,
                    block.name,
                    block.kind,
                    str(block.page),
                    status,
                    "; ".join(note for note in notes if note),
                    describe(params),
                    prose[:120],
                    clean(text),
                    clean(" ".join((block.arguments or [])[:4])),
                ]
            )
        )

    stale = set(UNCLEAR_MODES) - unclear_used
    if stale:
        print(f"UNCLEAR_MODES entries that match no row's parameter: {sorted(stale)}", file=sys.stderr)
        return 1
    rows.sort(key=lambda r: (r[0], r[1]))
    keys = [(r[0], r[1]) for r in rows]
    if len(set(keys)) != len(keys):
        print("duplicate (name, kind) rows", file=sys.stderr)
        return 1
    for row in rows:
        for p in row[4]:
            for value in (p.name, p.ty, p.alias):
                if not re.fullmatch(r"[A-Za-z0-9_]*", value):
                    print(f"unexpected character in {row[2]}: {value!r}", file=sys.stderr)
                    return 1

    with open(args[1], "w", encoding="utf-8", newline="\n") as handle:
        handle.write(render(len(blocks), rows, skipped, outside))
    if tsv_path is not None:
        with open(tsv_path, "w", encoding="utf-8", newline="\n") as handle:
            handle.write(
                "section\tname\tkind\tpage\tresult\trepairs and notes\tparameters\t"
                "prose after the end\tblock\tfirst lines under Arguments\n"
            )
            handle.write("\n".join(review) + "\n")
    print(
        f"blocks: {len(blocks)} rows: {len(rows)} skipped: {len(skipped)} "
        f"(data-type blocks left out: {data_type_blocks}; "
        f"Syntax headings outside a catalog section: {len(outside)})"
    )
    for name, kind, page, code in skipped:
        print(f"  skipped {name} ({kind.lower()}, p. {page}): {code}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
