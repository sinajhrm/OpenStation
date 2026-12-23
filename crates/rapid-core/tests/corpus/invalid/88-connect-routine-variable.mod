MODULE ConnectRoutineVariable
    ! expect: 'stop_int' is a routine data object
    ! Invalid: the connect target "must be (or represent) a module variable
    ! (not a routine variable)" (kernel 3HAC098388-001 §4.15).
    TRAP on_stop
        TPWrite "stopped";
    ENDTRAP

    PROC main()
        VAR intnum stop_int;
        CONNECT stop_int WITH on_stop;
    ENDPROC
ENDMODULE
