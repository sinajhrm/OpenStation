MODULE BadExponent
    ! expect: number has a broken exponent
    ! Exponent with sign but no digits is malformed.
    CONST num broken := 1.5E+;
    PROC main()
    ENDPROC
ENDMODULE
