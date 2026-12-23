MODULE CaseMissingColon
    ! expect: missing ':' after the CASE values (kernel §4.20) — found 'WaitTime'
    VAR num mode := 0;

    PROC main()
        TEST mode
        CASE 1
            WaitTime 1;
        DEFAULT:
            WaitTime 2;
        ENDTEST
    ENDPROC
ENDMODULE
