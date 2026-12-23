MODULE MoveJWrongShape
    ! expect: MoveJ expects 4 required arguments (ToPoint, Speed, Zone, Tool; 3HAC16581-1 rev J), found 3
    CONST robtarget p10 := [[600, 100, 500], [0, 0, 1, 0], [0, 0, 0, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];

    PROC main()
        ! MoveJ requires ToPoint, Speed, Zone, Tool (verified rev J shape);
        ! the tool is missing here.
        MoveJ p10, v1000, z50;
    ENDPROC
ENDMODULE
