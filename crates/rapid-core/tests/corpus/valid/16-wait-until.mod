MODULE WaitUntilForms
    ! WaitUntil [\InPos] Cond [\MaxTime] [\TimeFlag] [\PollRate]
    ! (3HAC16581-1 rev J, instruction summary verified).
    VAR bool timed_out := FALSE;
    VAR num level := 0;

    PROC main()
        WaitUntil di_ready = 1;
        WaitUntil \InPos, di_clamped = 1;
        WaitUntil level > 2.5 \MaxTime:=10;
        WaitUntil di_a = 1 AND di_b = 0 \MaxTime:=5 \TimeFlag:=timed_out;
        WaitUntil flag_go \PollRate:=0.2;
        IF timed_out THEN
            TPWrite "condition wait timed out";
        ENDIF
    ENDPROC
ENDMODULE
