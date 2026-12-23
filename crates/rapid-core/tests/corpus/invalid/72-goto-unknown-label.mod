MODULE GotoUnknownLabel
    ! expect: GOTO target 'finish' is not a label in this routine
    PROC main()
        GOTO finish;
        WaitTime 1;
    ENDPROC
ENDMODULE
