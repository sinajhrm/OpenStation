MODULE Rw6BeyondLatin1
    ! target: 6.10.01
    ! expect: (U+03A9) is not supported by RobotWare 6.10.01 (IRC5)
    ! Invalid for RobotWare 6: RAPID text is ISO 8859-1 (kernel
    ! 3HAC050946-001 rev L §2.1, p. 19). Latin-1 letters such as ä are
    ! fine; the string below holds a character beyond it.
    VAR string unit := "Ω";
ENDMODULE
