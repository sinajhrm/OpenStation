MODULE AssignToConst
    ! expect: cannot assign to 'max_speed' — it is declared CONST
    CONST num max_speed := 1500;

    PROC main()
        max_speed := 2000;
    ENDPROC
ENDMODULE
