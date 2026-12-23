MODULE ConstToVarParam
    ! expect: 'limit' is a constant, which a VAR parameter cannot take
    ! Invalid: the argument table of kernel 3HAC098388-001 §5.2 (p. 91)
    ! admits a constant only for in (and ref) parameters, never for VAR.
    CONST num limit := 10;

    PROC clamp(VAR num value)
        IF value > 5 value := 5;
    ENDPROC

    PROC main()
        clamp limit;
    ENDPROC
ENDMODULE
