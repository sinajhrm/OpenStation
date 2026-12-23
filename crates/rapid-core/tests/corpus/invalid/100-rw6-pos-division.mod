MODULE Rw6PosDivision
    ! target: 6.10.01
    ! expect: dividing a pos is not supported by RobotWare 6.10.01 (IRC5)
    ! Invalid for RobotWare 6.10: the RobotWare 6 kernel adds division of
    ! pos in 6.13 and scalar vector division of pos in 6.14 (3HAC050946-001
    ! rev L, revision table pp. 7-8). Valid from 6.14: 48-pos-division.mod.
    VAR pos offset := [100, 50, 0];
    VAR pos half := [0, 0, 0];

    PROC halve()
        half := offset / 2;
    ENDPROC
ENDMODULE
