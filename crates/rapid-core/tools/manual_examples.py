"""Write the example statements of the RobotWare 6 instructions manual as
small modules, to check them against the generated signature table.

Usage: python -I manual_examples.py <manual-text.txt> <out-dir>

The input is the text extract_pdf_text.py writes for 3HAC050917-001 rev AC.
For every instruction and function section, each line before its Syntax
heading that calls the section's builtin and reads as one statement (it may
run over up to four lines, and ends with its only ';') becomes
`<out-dir>/exNNNNN.mod`:

    MODULE exNNNNN
    PROC p()
    <the statement>
    ENDPROC
    ENDMODULE

`<out-dir>/index.tsv` names the builtin, the page and the statement of each
file. Run `rapid_check --robotware 6.16.04` over the modules (README.md): a
diagnostic that contains "syntax p." is the manual's own example failing the
manual's own Syntax block. Lines that are not RAPID fail to parse and do not
matter. The output folder holds text of the manual: keep it out of git.
"""

import importlib.util
import os
import sys


def load_generator():
    """gen_rw6_signatures.py from this script's folder (isolated mode keeps
    that folder off the import path), without writing a bytecode cache."""
    path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "gen_rw6_signatures.py")
    spec = importlib.util.spec_from_file_location("gen_rw6_signatures", path)
    if spec is None or spec.loader is None:
        raise SystemExit(f"cannot load {path}")
    module = importlib.util.module_from_spec(spec)
    sys.dont_write_bytecode = True
    # dataclasses looks the module up by name while the class is built.
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def main() -> int:
    if len(sys.argv) != 3:
        print("usage: manual_examples.py <manual-text.txt> <out-dir>", file=sys.stderr)
        return 2
    gen = load_generator()
    sections: dict[tuple[str, str, str], list[tuple[int, str]]] = {}
    for number, lines in gen.read_pages(sys.argv[1]):
        body, section = gen.split_furniture(lines)
        if section is None or section[0] == "3":
            continue
        sections.setdefault(section, []).extend((number, line) for line in body)
    out_dir = sys.argv[2]
    os.makedirs(out_dir, exist_ok=True)
    index = []
    for (chapter, _sec, name), lines in sections.items():
        upto = len(lines)
        for at, (_, line) in enumerate(lines):
            if line.strip() == "Syntax":
                upto = at
                break
        texts = [(number, gen.clean(line.strip())) for number, line in lines[:upto]]
        at = 0
        while at < len(texts):
            page, line = texts[at]
            if chapter == "1":
                calls = line.startswith(name + " ") or line == name + ";"
            else:
                calls = (name + "(") in line.replace(" (", "(")
            if not calls:
                at += 1
                continue
            statement = line
            last = at
            while not statement.endswith(";") and last + 1 < len(texts) and last - at < 3:
                last += 1
                statement += " " + texts[last][1]
            at = last + 1
            if not statement.endswith(";") or statement.count(";") != 1:
                continue
            label = f"ex{len(index) + 1:05d}"
            with open(os.path.join(out_dir, label + ".mod"), "w", encoding="utf-8", newline="\n") as out:
                out.write(f"MODULE {label}\nPROC p()\n{statement}\nENDPROC\nENDMODULE\n")
            index.append(f"{label}\t{name}\t{page}\t{statement}")
    with open(os.path.join(out_dir, "index.tsv"), "w", encoding="utf-8", newline="\n") as out:
        out.write("\n".join(index) + "\n")
    print(f"statements: {len(index)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
