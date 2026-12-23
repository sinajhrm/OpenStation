MODULE PersInitNotLiteral
    ! expect: the initial value of persistent 'offset' must be a literal expression
    ! Invalid: a persistent's initial value is a literal expression — "a
    ! single literal value (+ or - may precede a numerical literal) or a
    ! single aggregate with members that in turn are literal expressions"
    ! (kernel 3HAC098388-001 §3.3). A named constant is not a literal.
    CONST num base := 100;
    PERS num offset := base + 5;
ENDMODULE
