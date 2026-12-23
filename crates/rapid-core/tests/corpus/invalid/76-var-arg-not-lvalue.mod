MODULE VarArgNotLvalue
    ! expect: parameter 'counter' of 'bump' is VAR — the argument must be a variable
    PROC bump(VAR num counter)
        counter := counter + 1;
    ENDPROC

    PROC main()
        bump 5;
    ENDPROC
ENDMODULE
