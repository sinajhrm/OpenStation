MODULE MissingEndproc
    ! expect: missing ENDPROC — a procedure ends with ENDPROC (kernel §5.4) — found 'PROC'
    PROC first()
        WaitTime 1;

    PROC second()
        WaitTime 2;
    ENDPROC
ENDMODULE
