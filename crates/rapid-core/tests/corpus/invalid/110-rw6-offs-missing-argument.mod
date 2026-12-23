MODULE Rw6OffsMissingArgument
    ! target: 6.10.01
    ! expect: 'Offs' takes 4 required arguments, but 3 were given
    ! expect: syntax p. 1388
    ! Invalid for RobotWare 6: Offs takes Point, XOffset, YOffset and ZOffset
    ! (3HAC050917-001 rev AC, Offs syntax p. 1388); the Z offset is missing.
    CONST robtarget p10 := [[600, 100, 500], [0, 0, 1, 0], [0, 0, 0, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    VAR robtarget above;

    PROC main()
        above := Offs(p10, 0, 50);
    ENDPROC
ENDMODULE
