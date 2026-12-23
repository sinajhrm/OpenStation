MODULE MissingEndif
    ! expect: missing ENDIF — an IF … THEN block ends with ENDIF (kernel §4.16) — found 'ENDPROC'
    VAR num n := 1;

    ! The IF block is never closed: ENDPROC arrives where ELSEIF, ELSE or
    ! ENDIF was required. The parser must diagnose this without panicking.
    PROC main()
        IF n > 0 THEN
            n := 1;
    ENDPROC
ENDMODULE
