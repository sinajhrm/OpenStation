MODULE ConstCycle
    ! expect: constant 'first' is defined in terms of itself
    CONST num first := second + 1;
    CONST num second := first + 1;

    PROC main()
        WaitTime first;
    ENDPROC
ENDMODULE
