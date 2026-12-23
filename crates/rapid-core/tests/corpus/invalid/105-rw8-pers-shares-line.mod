MODULE Rw8PersSharesLine
    ! target: 8.3
    ! expect: the PERS declaration of 'feed' sharing its line with other code is not supported by RobotWare 8.3 (OmniCore)
    ! Invalid for RobotWare 8: "Each persistent declaration must stand
    ! alone on its line, with no additional statements following it"
    ! (kernel 3HAC098388-001 rev C §2.23, p. 48). RobotWare 6 states no such
    ! rule (3HAC050946-001 rev L §2.23, p. 46).
    PERS num feed := 1500; PERS num kerf := 2;
ENDMODULE
