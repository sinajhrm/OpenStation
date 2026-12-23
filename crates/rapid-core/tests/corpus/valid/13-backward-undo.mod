MODULE BackwardUndo
    CONST robtarget p_service := [[500, 0, 600], [0, 0, 1, 0], [0, 0, 0, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    VAR num steps := 0;

    ! BACKWARD gives the routine a behaviour for backward execution;
    ! UNDO runs if execution is aborted inside the routine.
    PROC approach(robtarget target)
        MoveL target, v500, fine, tool0;
        steps := steps + 1;
    BACKWARD
        MoveL target, v500, fine, tool0;
    UNDO
        steps := 0;
    ENDPROC

    PROC guarded()
        steps := steps + 1;
        WaitTime 0.1;
    ERROR
        TPWrite "error inside guarded";
        RAISE;
    UNDO
        steps := steps - 1;
    ENDPROC

    PROC main()
        approach p_service;
        guarded;
    ENDPROC
ENDMODULE
