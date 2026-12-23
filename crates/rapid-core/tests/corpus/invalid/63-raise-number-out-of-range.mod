MODULE RaiseOutOfRange
    ! expect: RAISE error numbers must be integers from 1 to 90 (kernel §4.11); this one is 91
    ! Invalid: a RAISE error number "must represent an integer value … in
    ! the range from 1 to 90" (kernel 3HAC098388-001 §4.11).
    CONST errnum too_high := 91;

    PROC main()
        RAISE too_high;
    ERROR
        RAISE;
    ENDPROC
ENDMODULE
