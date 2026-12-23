MODULE ErrorHandling
    VAR num attempts := 0;
    VAR num value := 0;
    VAR num divisor := 0;

    FUNC num safe_div(num a, num b)
        RETURN a / b;
    ERROR
        IF ERRNO = ERR_DIVZERO THEN
            RETURN 0;
        ENDIF
        RAISE;
    ENDFUNC

    PROC risky_io()
        attempts := attempts + 1;
        WaitDI di_ready, 1 \MaxTime:=2;
    ERROR
        IF ERRNO = ERR_WAIT_MAXTIME THEN
            IF attempts < 3 THEN
                RETRY;
            ELSE
                TPWrite "giving up after 3 attempts";
                TRYNEXT;
            ENDIF
        ENDIF
        RAISE;
    ENDPROC

    PROC main()
        value := safe_div(10, divisor);
        risky_io;
    ERROR
        TPWrite "unhandled error reached main";
        Stop;
    ENDPROC
ENDMODULE
