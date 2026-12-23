MODULE VarInitFunctionCall
    ! expect: the initializer of 'start_angle' must be a constant expression, but it calls 'Abs'
    ! Invalid: a variable's initializer is a constant expression, which "may
    ! not at any level contain variables, persistents or function calls"
    ! (kernel 3HAC098388-001 §3.2, §2.22).
    VAR num start_angle := Abs(-45);
ENDMODULE
