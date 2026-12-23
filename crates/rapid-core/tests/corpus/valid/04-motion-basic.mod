MODULE MotionBasic
    ! target: any
    ! target: 6.10.01
    ! target: 8.3
    CONST robtarget p10 := [[600, 100, 500], [0, 0, 1, 0], [0, 0, 0, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget p20 := [[600, -100, 500], [0, 0, 1, 0], [0, 0, 0, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget p30 := [[700, 0, 500], [0, 0, 1, 0], [0, 0, 0, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST jointtarget j_home := [[0, 0, 0, 0, 30, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    PERS tooldata gripper := [TRUE, [[0, 0, 115], [1, 0, 0, 0]], [0.8, [0, 0, 50], [1, 0, 0, 0], 0, 0, 0]];
    PERS wobjdata fixture1 := [FALSE, TRUE, "", [[800, 0, 600], [1, 0, 0, 0]], [[0, 0, 0], [1, 0, 0, 0]]];
    PERS loaddata part_load := [2.5, [0, 0, 40], [1, 0, 0, 0], 0, 0, 0];

    PROC main()
        ConfJ \On;
        ConfL \Off;
        SingArea \Wrist;
        AccSet 70, 70;
        VelSet 50, 800;

        MoveAbsJ j_home, v1000, z50, gripper;
        MoveJ p10, v1000, z50, gripper \WObj:=fixture1;
        MoveL p20, v500, fine, gripper \WObj:=fixture1;
        MoveC p20, p30, v300, z10, gripper \WObj:=fixture1;

        ! Switch arguments on motion instructions.
        MoveJ \Conc, p10, v1000 \V:=1200, z50 \Z:=60, gripper \WObj:=fixture1;
        ! VERIFIED: \TLoad is a RobotWare 6 MoveL argument, a PERS of loaddata,
        ! and \ID follows ToPoint (3HAC050917-001 rev AC, MoveL syntax p. 466).
        ! The RobotWare 5.13 manual (3HAC16581-1 rev J) has no \TLoad.
        MoveL p20 \ID:=11, v500 \T:=4, fine, gripper \WObj:=fixture1 \TLoad:=part_load;

        StopMove;
        StartMove;
        Stop;
    ENDPROC
ENDMODULE
