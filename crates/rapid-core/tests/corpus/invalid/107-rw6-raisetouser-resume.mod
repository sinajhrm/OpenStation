MODULE Rw6RaiseToUserResume (SYSMODULE, NOSTEPIN)
    ! target: 6.10.01
    ! expect: the argument \Resume of RaiseToUser is not supported by RobotWare 6.10.01 (IRC5)
    ! Invalid for RobotWare 6: \Resume is the RobotWare 8 switch (kernel
    ! 3HAC098388-001 rev C §7.3, p. 107); RobotWare 6 spells it \Continue
    ! (3HAC050917-001 rev AC, pp. 584-585; see 47-rw6-break-instruction.mod).
    VAR num reg1 := 0;

    PROC divide(num by)
        reg1 := 10 / by;
    ERROR
        RaiseToUser \Resume;
    ENDPROC
ENDMODULE
