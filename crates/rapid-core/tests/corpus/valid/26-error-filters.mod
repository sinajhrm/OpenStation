MODULE ErrorFilters
    VAR num tries := 0;
    VAR num outcome := 0;

    FUNC num risky(num d)
        RETURN 100 / d;
    ERROR (ERR_DIVZERO)
        RETURN 0;
    ENDFUNC

    PROC guarded()
        tries := tries + 1;
        WaitDI di_ack, 1 \MaxTime:=1;
        outcome := risky(tries - 1);
    ERROR (ERR_WAIT_MAXTIME, ERR_DIVZERO)
        IF ERRNO = ERR_WAIT_MAXTIME AND tries < 3 THEN
            RETRY;
        ENDIF
        TPWrite "giving up";
        TRYNEXT;
    ENDPROC

    PROC main()
        guarded;
        TPWrite "outcome: " \Num:=outcome;
    ENDPROC
ENDMODULE
