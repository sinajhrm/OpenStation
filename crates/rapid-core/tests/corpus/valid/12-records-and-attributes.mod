MODULE SysHelpers (SYSMODULE, NOSTEPIN)
    ! Module attribute list verified: 3HAC16581-1 rev J p. 330 shows
    ! "MODULE proc_module (SYSMODULE, NOSTEPIN)".
    RECORD gridpoint
        num row;
        num col;
        pos location;
    ENDRECORD

    LOCAL RECORD limits
        num low;
        num high;
    ENDRECORD

    TASK PERS num shared_counter := 0;
    VAR gridpoint current;
    VAR limits span := [0, 10];

    PROC main()
        current.row := 1;
        current.col := 2;
        current.location := [100, 200, 0];
        current.location.z := current.location.z + 5;
        shared_counter := shared_counter + 1;
    ENDPROC
ENDMODULE
