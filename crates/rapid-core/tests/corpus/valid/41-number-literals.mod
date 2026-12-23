MODULE NumberLiterals
    ! Every numeric literal form of kernel 3HAC098388-001 §2.5: integers,
    ! decimals with a leading or trailing point, exponents, and the 0d / 0x /
    ! 0o / 0b prefixed forms (prefix letter in either case).
    CONST num dec := 255;
    CONST num lead := .5;
    CONST num trail := 2.;
    CONST num trail_exp := 2.E3;
    CONST num lead_exp := .5E2;
    CONST num expo := 1.5E3;
    CONST num neg_exp := 25E-2;
    CONST num prefixed_dec := 0d255;
    CONST num prefixed_exp := 0D1E2;
    CONST num hex := 0xFF;
    CONST num hex_mixed := 0XfF;
    CONST num octal := 0o377;
    CONST num binary := 0B11111111;
    VAR num total := 0;

    PROC main()
        total := hex + hex_mixed + octal + binary + dec + prefixed_dec;
        IF total <> 6 * 255 THEN
            TPWrite "radix mismatch";
        ENDIF
        total := lead + trail + trail_exp + lead_exp + expo + neg_exp + prefixed_exp;
    ENDPROC
ENDMODULE
