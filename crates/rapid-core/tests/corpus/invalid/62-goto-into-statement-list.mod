MODULE GotoIntoList
    ! expect: GOTO 'inside' would jump into another statement list
    ! Invalid: "A goto statement may not transfer control into a statement
    ! list" (kernel 3HAC098388-001 §4.7) — the label sits inside the IF.
    VAR num n := 0;

    PROC main()
        GOTO inside;
        IF n = 0 THEN
            inside:
            n := 1;
        ENDIF
    ENDPROC
ENDMODULE
