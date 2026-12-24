MODULE WaitUntilDemo
    ! Polled waits: a poll rate, a time limit with a flag, the default rate.
    VAR bool bLate := FALSE;
    PROC main()
        WaitUntil diReady = 1 \PollRate:=0.25;
        SetDO doGo, 1;
        WaitUntil diPart = 1 \MaxTime:=0.5 \TimeFlag:=bLate;
        IF bLate THEN
            TPWrite "no part in time";
        ENDIF
        WaitUntil DInput(diReady) = 0 OR diPart = 1;
        SetDO doGo, 0;
    ENDPROC
ENDMODULE
