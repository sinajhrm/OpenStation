MODULE Rw6MoveLIdBeforeToPoint
    ! target: 6.10.01
    ! expect: arguments to 'MoveL' must follow its parameter order
    ! expect: syntax p. 466
    ! Invalid for RobotWare 6: \ID follows ToPoint in the parameter list of
    ! MoveL (3HAC050917-001 rev AC, MoveL syntax p. 466). Written before the
    ! target, the arguments are out of order (see 04-motion-basic.mod for the
    ! valid form).
    CONST robtarget p20 := [[600, -100, 500], [0, 0, 1, 0], [0, 0, 0, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    PERS tooldata gripper := [TRUE, [[0, 0, 115], [1, 0, 0, 0]], [0.8, [0, 0, 50], [1, 0, 0, 0], 0, 0, 0]];

    PROC main()
        MoveL \ID:=11, p20, v500, fine, gripper;
    ENDPROC
ENDMODULE
