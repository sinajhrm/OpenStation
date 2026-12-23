MODULE NumberRunsIntoName
    ! expect: a number runs straight into a name
    ! Invalid at the lexical level: a numeric literal must be separated from
    ! a following identifier by whitespace (kernel 3HAC098388-001 §2.2).
    VAR num count := 0;

    PROC main()
        count := 3count;
    ENDPROC
ENDMODULE
