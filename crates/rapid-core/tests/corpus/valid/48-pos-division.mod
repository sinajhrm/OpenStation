MODULE PosDivision
    ! pos / num is "scalar vector division" (kernel 3HAC050946-001 rev L
    ! p. 63; 3HAC098388-001 rev C p. 65). RobotWare 6 has it from 6.14 (its
    ! kernel's revision table, pp. 7-8); 6.10 does not (see the invalid
    ! 100-rw6-pos-division.mod).
    ! target: any
    ! target: 6.14
    ! target: 8.3
    VAR pos offset := [100, 50, 0];
    VAR pos half := [0, 0, 0];

    PROC halve()
        half := offset / 2;
    ENDPROC
ENDMODULE
