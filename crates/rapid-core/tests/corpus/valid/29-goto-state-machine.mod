MODULE GotoStateMachine
    ! Label-driven flow, GOTO Limitations respected (3HAC16581-1 rev J,
    ! p. 117-118): targets stay in the same routine, jumps leave blocks but
    ! never enter them.
    VAR num pressure := 0;
    VAR num vented := 0;

    PROC main()
        idle:
        WaitUntil di_start = 1 \MaxTime:=60;
        pressure := 0;

        pressurize:
        pressure := pressure + 10;
        IF pressure < 50 GOTO pressurize;
        IF di_abort = 1 GOTO vent;
        TPWrite "holding at " \Num:=pressure;
        WaitTime 2;

        vent:
        WHILE pressure > 0 DO
            pressure := pressure - 25;
            IF pressure < 0 THEN
                pressure := 0;
            ENDIF
        ENDWHILE
        vented := vented + 1;
        IF vented < 3 GOTO idle;
        TPWrite "done venting cycles" \Num:=vented;
    ENDPROC
ENDMODULE
