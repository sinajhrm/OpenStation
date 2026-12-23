MODULE ConstDivZero
    ! expect: division by zero in a constant expression
    CONST num broken := 100 / 0;

    PROC main()
        WaitTime broken;
    ENDPROC
ENDMODULE
