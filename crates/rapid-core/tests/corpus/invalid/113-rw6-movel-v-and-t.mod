MODULE Rw6MoveLVAndT
    ! target: 6.10.01
    ! expect: '\T' and '\V' exclude each other in 'MoveL'
    ! expect: syntax p. 466
    ! Invalid for RobotWare 6: MoveL takes \V or \T after Speed, not both
    ! (3HAC050917-001 rev AC, MoveL syntax p. 466: "[\V] | [\T]").
    CONST robtarget p20 := [[600, -100, 500], [0, 0, 1, 0], [0, 0, 0, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    PERS tooldata gripper := [TRUE, [[0, 0, 115], [1, 0, 0, 0]], [0.8, [0, 0, 50], [1, 0, 0, 0], 0, 0, 0]];

    PROC main()
        MoveL p20, v500 \V:=600 \T:=4, fine, gripper;
    ENDPROC
ENDMODULE
