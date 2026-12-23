MODULE NumberForms
    ! Numeric literal spellings verified against 3HAC16581-1 rev J section 3.34
    ! (num): integer, decimal, exponent; +/- are operators, not literal signs.
    CONST num plain := 5;
    CONST num negative := -5;
    CONST num decimal := 3.45;
    CONST num exp_int := 2E3;
    CONST num exp_frac := 2.5E-2;
    CONST num exp_big := 9E9;
    CONST num combined := -2.5E-2;
    VAR num probe := 0;

    PROC main()
        probe := plain + negative;
        probe := probe + decimal * exp_int;
        probe := probe - exp_frac / 2.5E1;
        IF combined < 0 AND exp_big > 1E6 THEN
            TPWrite "literal forms behave" \Num:=probe;
        ENDIF
    ENDPROC
ENDMODULE
