MODULE Rw6ConfJSwitchWithValue
    ! target: 6.10.01
    ! expect: '\On' is a switch
    ! expect: syntax p. 159
    ! Invalid for RobotWare 6: \On and \Off of ConfJ are switches
    ! (3HAC050917-001 rev AC, ConfJ syntax p. 159); a switch carries no value.
    PROC main()
        ConfJ \On:=TRUE;
    ENDPROC
ENDMODULE
