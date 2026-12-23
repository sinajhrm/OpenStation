//! The generated RAPID module the parse budget is measured on.
//!
//! Not a benchmark by itself (the manifest turns bench auto-discovery off):
//! `benches/parse_bench.rs` (criterion) and `examples/parse_budget.rs` (the
//! hard 100 ms check) both include this file, so they time the same text.
//!
//! Changing the text changes what is measured. CI's `bench` job compares a
//! commit with its base only while this file is the same in both.

use std::fmt::Write as _;

/// Deterministically generate a module of at least `min_lines` source lines.
///
/// The module is realistic in shape (declarations, motion calls with switch
/// arguments, control flow, expressions) and parses with zero diagnostics;
/// both users check that before they measure.
pub fn generate_module(min_lines: usize) -> String {
    let mut src = String::with_capacity(min_lines * 40);
    src.push_str("MODULE GeneratedBench\n");
    src.push_str("    PERS tooldata gripper := [TRUE, [[0, 0, 115], [1, 0, 0, 0]], [0.8, [0, 0, 50], [1, 0, 0, 0], 0, 0, 0]];\n");
    src.push_str("    PERS wobjdata fixture1 := [FALSE, TRUE, \"\", [[800, 0, 600], [1, 0, 0, 0]], [[0, 0, 0], [1, 0, 0, 0]]];\n");
    src.push_str("    VAR num total := 0;\n");

    let mut i = 0;
    while src.lines().count() < min_lines.saturating_sub(2) {
        i += 1;
        let _ = write!(
            src,
            "    CONST robtarget p{i} := [[{x}, {y}, 500], [0, 0, 1, 0], [0, 0, 0, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];\n\
                 PROC cycle{i}(num count, \\switch fast, \\num speed_override)\n\
                     VAR num k := 0;\n\
                     MoveJ p{i}, v1000, z50, gripper \\WObj:=fixture1;\n\
                     FOR idx FROM 1 TO count DO\n\
                         IF idx MOD 2 = 0 THEN\n\
                             MoveL p{i}, v500 \\T:=4, fine, gripper \\WObj:=fixture1;\n\
                             total := total + idx * 2 - 1;\n\
                         ELSEIF idx > 10 THEN\n\
                             GOTO done{i};\n\
                         ENDIF\n\
                         WHILE k < idx DO\n\
                             k := k + 1;\n\
                         ENDWHILE\n\
                         TEST idx\n\
                         CASE 1, 2:\n\
                             total := total + Abs(-idx);\n\
                         DEFAULT:\n\
                             WaitTime 0.01;\n\
                         ENDTEST\n\
                     ENDFOR\n\
                     done{i}:\n\
                     TPWrite \"cycle done\" \\Num:=total;\n\
                 ERROR\n\
                     RAISE;\n\
                 ENDPROC\n",
            x = 600 + (i % 50),
            y = (i % 200) - 100,
        );
    }
    src.push_str("ENDMODULE\n");
    src
}
