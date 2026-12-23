MODULE PersistentInRoutine
    ! expect: persistent 'counter' is declared inside a routine
    ! Invalid: "Persistent data can be declared only at module level, not
    ! inside a routine" (kernel 3HAC098388-001 §2.23).
    PROC main()
        PERS num counter := 0;
        counter := counter + 1;
    ENDPROC
ENDMODULE
