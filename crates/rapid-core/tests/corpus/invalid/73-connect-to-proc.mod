MODULE ConnectToProc
    ! expect: CONNECT needs a TRAP routine after WITH, but 'not_a_trap' is a procedure
    VAR intnum feeder_int;

    PROC not_a_trap()
        WaitTime 1;
    ENDPROC

    PROC main()
        CONNECT feeder_int WITH not_a_trap;
    ENDPROC
ENDMODULE
