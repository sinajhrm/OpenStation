MODULE ElseifWithoutThen
    ! expect: missing THEN after the ELSEIF condition (kernel §4.16) — found 'n'
    VAR num n := 0;

    PROC main()
        IF n > 0 THEN
            n := 1;
        ELSEIF n < 0
            n := -1;
        ENDIF
    ENDPROC
ENDMODULE
