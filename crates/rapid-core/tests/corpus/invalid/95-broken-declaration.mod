MODULE BrokenDecl
    ! expect: found ':='
    ! The first declaration is missing its name. The parser must report it,
    ! recover, and still parse the following declaration and procedure.
    VAR num := 5;
    VAR num ok := 1;

    PROC main()
        ok := ok + 1;
    ENDPROC
ENDMODULE
