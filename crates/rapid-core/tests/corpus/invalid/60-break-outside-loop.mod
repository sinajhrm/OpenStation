MODULE BreakOutsideLoop
    ! expect: BREAK may only be used inside a WHILE or FOR loop
    ! Invalid: "Break may only be used in a While or a For loop"
    ! (kernel 3HAC098388-001 §4.8). An IF is not a loop.
    VAR num n := 0;

    PROC main()
        IF n > 3 THEN
            BREAK;
        ENDIF
    ENDPROC
ENDMODULE
