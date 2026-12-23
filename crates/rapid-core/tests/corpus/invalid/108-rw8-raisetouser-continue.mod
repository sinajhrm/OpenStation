MODULE Rw8RaiseToUserContinue (SYSMODULE, NOSTEPIN)
    ! target: 8.3
    ! target: any
    ! expect: '\Continue' cannot name an argument: CONTINUE is a reserved word in RobotWare 8
    ! expect: RobotWare 8 spells the RaiseToUser switch \Resume
    ! Invalid for RobotWare 8: CONTINUE is a reserved word there (kernel
    ! 3HAC098388-001 rev C §2.4, p. 24), so the RobotWare 6 spelling
    ! \Continue cannot name a switch; RobotWare 8 uses \Resume (§7.3,
    ! p. 107).
    VAR num reg1 := 0;

    PROC divide(num by)
        reg1 := 10 / by;
    ERROR
        RaiseToUser \Continue;
    ENDPROC
ENDMODULE
