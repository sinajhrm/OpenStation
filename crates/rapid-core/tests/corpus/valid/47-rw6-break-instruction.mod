MODULE Rw6Words (SYSMODULE, NOSTEPIN)
    ! RobotWare 6 reserves neither BREAK nor CONTINUE (kernel 3HAC050946-001
    ! rev L §2.4, p. 22). Break is the instruction that stops program
    ! execution (3HAC050917-001 rev AC, p. 53), CONTINUE is an ordinary
    ! name, and \Continue is a switch of RaiseToUser (pp. 583-585), used
    ! here as in the manual's example: in the error handler of a NOSTEPIN
    ! routine.
    ! target: 6.10.01
    ! target: 6.16.03
    VAR bool continue := FALSE;
    VAR errnum err_divided := -1;
    VAR num reg1 := 0;

    PROC inspect()
        IF NOT continue THEN
            Break;
        ENDIF
        continue := TRUE;
    ENDPROC

    PROC divide(num by)
        reg1 := 10 / by;
    ERROR
        IF ERRNO = ERR_DIVZERO THEN
            RaiseToUser \Continue \ErrorNumber:=err_divided;
        ELSE
            RaiseToUser \BreakOff;
        ENDIF
    ENDPROC
ENDMODULE
