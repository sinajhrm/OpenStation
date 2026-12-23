MODULE CrossSectionGoto
    ! expect: GOTO 'cleanup' would jump into another statement list
    PROC main()
        GOTO cleanup;
        WaitTime 1;
    ERROR
        cleanup:
        TPWrite "in the error handler";
    ENDPROC
ENDMODULE
