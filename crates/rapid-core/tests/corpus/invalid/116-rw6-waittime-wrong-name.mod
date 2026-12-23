MODULE Rw6WaitTimeWrongName
    ! target: 6.10.01
    ! expect: 'WaitTime' expects its parameter 'Time' here, but this argument is named 'Seconds'
    ! expect: syntax p. 1081
    ! Invalid for RobotWare 6: the parameter of WaitTime is named Time
    ! (3HAC050917-001 rev AC, WaitTime syntax p. 1081); a named argument must
    ! use that name.
    PROC main()
        WaitTime Seconds:=2;
    ENDPROC
ENDMODULE
