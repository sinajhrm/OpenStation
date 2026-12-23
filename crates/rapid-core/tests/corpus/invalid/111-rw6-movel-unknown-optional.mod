MODULE Rw6MoveLUnknownOptional
    ! target: 6.10.01
    ! expect: 'MoveL' has no optional parameter '\WorkObj'
    ! expect: syntax p. 466
    ! Invalid for RobotWare 6: the work object argument of MoveL is \WObj
    ! (3HAC050917-001 rev AC, MoveL syntax p. 466); it has no \WorkObj.
    CONST robtarget p20 := [[600, -100, 500], [0, 0, 1, 0], [0, 0, 0, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    PERS tooldata gripper := [TRUE, [[0, 0, 115], [1, 0, 0, 0]], [0.8, [0, 0, 50], [1, 0, 0, 0], 0, 0, 0]];
    PERS wobjdata fixture1 := [FALSE, TRUE, "", [[800, 0, 600], [1, 0, 0, 0]], [[0, 0, 0], [1, 0, 0, 0]]];

    PROC main()
        MoveL p20, v500, fine, gripper \WorkObj:=fixture1;
    ENDPROC
ENDMODULE
