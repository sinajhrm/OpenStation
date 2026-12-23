MODULE DnumLiterals
    ! A numeric literal serves num and dnum alike: the kernel's own example
    ! declares "VAR dnum value;" and assigns "value := 2E+43;"
    ! (3HAC098388-001 §2.13). dnum keeps integers exact up to
    ! 4503599627370496 (same section).
    VAR dnum value;
    VAR dnum exact := 4503599627370496;
    VAR dnum below := -1;

    FUNC dnum twice(dnum x)
        RETURN x * 2;
    ENDFUNC

    PROC main()
        value := 2E+43;
        below := twice(below);
    ENDPROC
ENDMODULE
