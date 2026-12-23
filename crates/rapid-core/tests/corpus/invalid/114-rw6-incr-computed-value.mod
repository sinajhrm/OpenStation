MODULE Rw6IncrComputedValue
    ! target: 6.10.01
    ! expect: of 'Incr' is INOUT
    ! expect: syntax p. 264
    ! Invalid for RobotWare 6: Incr changes its argument, a variable or
    ! persistent (3HAC050917-001 rev AC, Incr syntax p. 264: INOUT); a
    ! computed value cannot be changed.
    VAR num parts := 0;

    PROC main()
        Incr parts + 1;
    ENDPROC
ENDMODULE
