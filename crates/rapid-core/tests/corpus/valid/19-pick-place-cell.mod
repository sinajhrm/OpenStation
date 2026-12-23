MODULE PickPlaceCell
    CONST robtarget p_home := [[500, 0, 600], [0, 0, 1, 0], [0, 0, 0, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget p_pick := [[650, -200, 240], [0, 0.7071, 0.7071, 0], [-1, 0, -1, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget p_place := [[650, 220, 260], [0, 0.7071, 0.7071, 0], [0, 0, 0, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    PERS tooldata gripper := [TRUE, [[0, 0, 115], [1, 0, 0, 0]], [0.8, [0, 0, 50], [1, 0, 0, 0], 0, 0, 0]];
    PERS wobjdata fixture1 := [FALSE, TRUE, "", [[800, 0, 600], [1, 0, 0, 0]], [[0, 0, 0], [1, 0, 0, 0]]];
    VAR num cycle_count := 0;
    VAR bool cell_ok := TRUE;

    PROC init_cell()
        ConfJ \On;
        SingArea \Wrist;
        AccSet 80, 80;
        Reset do_gripper;
        MoveAbsJ j_start, v1000, z50, gripper;
    ENDPROC

    PROC pick()
        MoveJ Offs(p_pick, 0, 0, 80), v1000, z20, gripper \WObj:=fixture1;
        MoveL p_pick, v200, fine, gripper \WObj:=fixture1;
        Set do_gripper;
        WaitDI di_part_held, 1 \MaxTime:=2;
        MoveL Offs(p_pick, 0, 0, 80), v500, z10, gripper \WObj:=fixture1;
    ERROR
        IF ERRNO = ERR_WAIT_MAXTIME THEN
            Reset do_gripper;
            cell_ok := FALSE;
            TPWrite "pick failed: no part detected";
            TRYNEXT;
        ENDIF
        RAISE;
    ENDPROC

    PROC place()
        MoveJ Offs(p_place, 0, 0, 80), v1000, z20, gripper \WObj:=fixture1;
        MoveL p_place, v200, fine, gripper \WObj:=fixture1;
        Reset do_gripper;
        WaitDI di_part_held, 0 \MaxTime:=2;
        MoveL Offs(p_place, 0, 0, 80), v500, z10, gripper \WObj:=fixture1;
    ENDPROC

    PROC main()
        init_cell;
        WHILE cell_ok AND cycle_count < 100 DO
            WaitDI di_part_present, 1;
            pick;
            IF cell_ok THEN
                place;
                cycle_count := cycle_count + 1;
            ENDIF
        ENDWHILE
        MoveJ p_home, v1000, z50, gripper;
        TPWrite "cycles completed: " \Num:=cycle_count;
    ENDPROC
ENDMODULE
