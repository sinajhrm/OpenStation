MODULE FuncWithoutReturn
    ! expect: function 'twice' has no RETURN statement
    ! Invalid: "The evaluation of a function must be terminated by a return
    ! statement" (kernel 3HAC098388-001 §5.5) — this one has none.
    VAR num last := 0;

    FUNC num twice(num v)
        last := v * 2;
    ENDFUNC

    PROC main()
        last := twice(4);
    ENDPROC
ENDMODULE
