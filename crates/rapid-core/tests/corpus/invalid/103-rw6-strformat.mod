MODULE Rw6StrFormat
    ! target: 6.10.01
    ! expect: the function StrFormat is not supported by RobotWare 6.10.01 (IRC5): RobotWare 6 adds it in 6.11
    ! Invalid for RobotWare 6.10: StrFormat is added in 6.11
    ! (3HAC050917-001 rev AC, revision table p. 23).
    VAR string label := "";

    PROC name_plate(num plate)
        label := StrFormat("plate {1}" \Arg1:=NumToStr(plate, 0));
    ENDPROC
ENDMODULE
