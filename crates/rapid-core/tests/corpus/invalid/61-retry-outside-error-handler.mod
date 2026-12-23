MODULE RetryOutsideHandler
    ! expect: RETRY can only appear in the ERROR handler of a routine
    ! Invalid: "The retry statement can only appear in the error handler of a
    ! routine" (kernel 3HAC098388-001 §4.13).
    PROC main()
        TPWrite "trying";
        RETRY;
    ENDPROC
ENDMODULE
