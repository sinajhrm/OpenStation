MODULE BadRadixDigits
    ! expect: prefixed number has no digits of its base
    ! Invalid at the lexical level: an octal literal takes the digits 0-7
    ! only (kernel 3HAC098388-001 §2.5, <octal integer>).
    CONST num mask := 0o9;
ENDMODULE
