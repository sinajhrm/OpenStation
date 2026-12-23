MODULE AllSections
    CONST robtarget p_work := [[450, 0, 350], [0, 0, 1, 0], [0, 0, 0, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    PERS tooldata welder := [TRUE, [[0, 0, 140], [1, 0, 0, 0]], [1.2, [0, 0, 70], [1, 0, 0, 0], 0, 0, 0]];
    VAR num arcs := 0;

    PROC weld_seam()
        VAR num retries := 0;
        MoveL p_work, v100, fine, welder;
        Set do_arc;
        arcs := arcs + 1;
        WaitDI di_arc_ok, 1 \MaxTime:=1;
        Reset do_arc;
    BACKWARD
        MoveL p_work, v100, fine, welder;
    ERROR (ERR_WAIT_MAXTIME)
        retries := retries + 1;
        IF retries <= 2 THEN
            RETRY;
        ENDIF
        Reset do_arc;
        RAISE;
    UNDO
        Reset do_arc;
    ENDPROC

    PROC main()
        weld_seam;
        TPWrite "arcs struck: " \Num:=arcs;
    ENDPROC
ENDMODULE
