MODULE ConveyorStateMachine
    VAR num state := 0;
    VAR num parts_seen := 0;
    VAR bool running := TRUE;

    PROC main()
        WHILE running DO
            TEST state
            CASE 0:
                ! Waiting for a part.
                WaitUntil di_part_at_gate = 1 \MaxTime:=30;
                state := 1;
            CASE 1:
                ! Clamp and verify.
                Set do_clamp;
                WaitDI di_clamped, 1 \MaxTime:=2;
                parts_seen := parts_seen + 1;
                state := 2;
            CASE 2, 3:
                ! Release states share a body.
                Reset do_clamp;
                WaitDI di_clamped, 0;
                state := 0;
            DEFAULT:
                TPWrite "illegal state" \Num:=state;
                running := FALSE;
            ENDTEST
            IF parts_seen >= 10 THEN
                running := FALSE;
            ENDIF
        ENDWHILE
    ERROR
        IF ERRNO = ERR_WAIT_MAXTIME THEN
            TPWrite "conveyor starved; stopping";
            running := FALSE;
            TRYNEXT;
        ENDIF
        RAISE;
    ENDPROC
ENDMODULE
