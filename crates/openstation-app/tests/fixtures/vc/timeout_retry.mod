MODULE TimeoutRetry
    ! The answer comes only on the third start: two timeouts, each handled
    ! and retried.
    VAR num nTry := 0;
    PROC main()
        SetDO doStart, 1;
        WaitDI diDone, 1 \MaxTime:=0.5;
        SetDO doStart, 0;
    ERROR
        IF ERRNO = ERR_WAIT_MAXTIME AND nTry < 2 THEN
            nTry := nTry + 1;
            SetDO doStart, 0;
            WaitTime 0.1;
            SetDO doStart, 1;
            RETRY;
        ENDIF
        RAISE;
    ENDPROC
ENDMODULE
