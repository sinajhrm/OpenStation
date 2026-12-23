MODULE SignalDeclarations
    ! Signal-typed and interrupt-typed data declarations; the signal types
    ! come from the system pool (single-module checking tolerates them, A9).
    VAR signaldi local_di;
    VAR signaldo local_do;
    VAR signalai local_ai;
    VAR intnum feeder_int;
    VAR errnum my_errno := 0;
    CONST dionum closed := 1;
    LOCAL VAR num poll_count := 0;

    PROC main()
        CONNECT feeder_int WITH on_feeder;
        ISignalDI di_feeder, 1, feeder_int;
        WHILE poll_count < 5 DO
            poll_count := poll_count + 1;
            WaitTime 0.2;
        ENDWHILE
        IDelete feeder_int;
    ENDPROC

    TRAP on_feeder
        TPWrite "feeder input";
    ENDTRAP
ENDMODULE
