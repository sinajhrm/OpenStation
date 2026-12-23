MODULE Rw6AbsStringArgument
    ! target: 6.10.01
    ! expect: parameter 'Value' of 'Abs' takes a num, but this argument has the type string
    ! expect: syntax p. 1147
    ! Invalid for RobotWare 6: Abs takes a num (3HAC050917-001 rev AC, Abs
    ! syntax p. 1147); a string literal is not one.
    VAR num distance := 0;

    PROC main()
        distance := Abs("12");
    ENDPROC
ENDMODULE
