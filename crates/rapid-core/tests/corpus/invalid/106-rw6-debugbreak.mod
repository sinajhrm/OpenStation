MODULE Rw6DebugBreak
    ! target: 6.10.01
    ! expect: the instruction DebugBreak is not supported by RobotWare 6.10.01 (IRC5)
    ! Invalid for RobotWare 6: DebugBreak is the RobotWare 8 breakpoint
    ! (kernel 3HAC098388-001 rev C §11, p. 141). The RobotWare 6
    ! instructions manual has Break for this (3HAC050917-001 rev AC, p. 53).
    PROC inspect()
        DebugBreak;
    ENDPROC
ENDMODULE
