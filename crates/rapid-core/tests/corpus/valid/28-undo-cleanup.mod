MODULE UndoCleanup
    VAR num held_resources := 0;
    VAR bool lamp_on := FALSE;

    PROC acquire()
        Set do_lock;
        held_resources := held_resources + 1;
        Set do_lamp;
        lamp_on := TRUE;
        WaitDI di_granted, 1 \MaxTime:=3;
    UNDO
        ! Runs if execution is aborted inside this routine: release cleanly.
        Reset do_lock;
        IF lamp_on THEN
            Reset do_lamp;
        ENDIF
        held_resources := held_resources - 1;
    ENDPROC

    PROC main()
        acquire;
        TPWrite "resources held: " \Num:=held_resources;
        Reset do_lock;
        Reset do_lamp;
    ENDPROC
ENDMODULE
