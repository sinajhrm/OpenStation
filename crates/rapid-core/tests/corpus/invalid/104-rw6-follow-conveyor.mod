MODULE Rw6FollowConveyor
    ! target: 6.10.01
    ! expect: the argument \FollowConveyor of MoveL is not supported by RobotWare 6.10.01 (IRC5): RobotWare 6 adds it in 6.15.07
    ! Invalid for RobotWare 6.10: MoveL's \FollowConveyor switch is added
    ! in 6.15.07 (3HAC050917-001 rev AC, revision table p. 24).
    CONST robtarget p_pick := [[500, 0, 300], [0, 0, 1, 0], [0, 0, 0, 0], [9E+09, 9E+09, 9E+09, 9E+09, 9E+09, 9E+09]];

    PROC pick()
        MoveL p_pick, v500, fine, tool0 \FollowConveyor;
    ENDPROC
ENDMODULE
