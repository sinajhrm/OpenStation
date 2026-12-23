MODULE WholeCellDemo
    ! A small but complete cell: configuration, interrupts, motion, I/O,
    ! error recovery and reporting in one module.
    ! Type definitions come first, then data, then routines (kernel §9.2).
    RECORD cycle_stats
        num good;
        num bad;
    ENDRECORD

    CONST robtarget p_safe := [[500, 0, 700], [0, 0, 1, 0], [0, 0, 0, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget p_feed := [[700, -150, 220], [0, 0.7071, 0.7071, 0], [-1, 0, -1, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget p_out := [[700, 180, 240], [0, 0.7071, 0.7071, 0], [0, 0, 0, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST speeddata v_fast := [1500, 500, 5000, 1000];
    CONST speeddata v_touch := [80, 50, 1000, 200];
    CONST zonedata z_path := [FALSE, 20, 30, 30, 3, 30, 3];
    PERS tooldata gripper := [TRUE, [[0, 0, 115], [1, 0, 0, 0]], [0.8, [0, 0, 50], [1, 0, 0, 0], 0, 0, 0]];

    VAR cycle_stats stats := [0, 0];
    VAR intnum guard_int;
    VAR bool guard_tripped := FALSE;
    VAR num consecutive_faults := 0;

    LOCAL PROC configure()
        ConfL \Off;
        AccSet 90, 90;
        CONNECT guard_int WITH on_guard;
        ISignalDI di_guard, 0, guard_int;
    ENDPROC

    LOCAL PROC fetch_part()
        MoveJ Offs(p_feed, 0, 0, 100), v_fast, z_path, gripper;
        MoveL p_feed, v_touch, fine, gripper;
        Set do_gripper;
        WaitDI di_part_held, 1 \MaxTime:=1.5;
        MoveL Offs(p_feed, 0, 0, 100), v_fast, z_path, gripper;
    ERROR (ERR_WAIT_MAXTIME)
        Reset do_gripper;
        consecutive_faults := consecutive_faults + 1;
        IF consecutive_faults < 3 THEN
            RETRY;
        ENDIF
        RAISE;
    ENDPROC

    LOCAL PROC deliver_part()
        MoveJ Offs(p_out, 0, 0, 100), v_fast, z_path, gripper;
        MoveL p_out, v_touch, fine, gripper;
        Reset do_gripper;
        MoveL Offs(p_out, 0, 0, 100), v_fast, z_path, gripper;
        stats.good := stats.good + 1;
        consecutive_faults := 0;
    ENDPROC

    LOCAL FUNC bool should_continue(num wanted)
        IF guard_tripped THEN
            RETURN FALSE;
        ENDIF
        RETURN stats.good < wanted;
    ENDFUNC

    PROC main()
        configure;
        MoveJ p_safe, v_fast, z_path, gripper;
        WHILE should_continue(25) DO
            fetch_part;
            deliver_part;
        ENDWHILE
        MoveJ p_safe, v_fast, z_path, gripper;
        TEST stats.bad
        CASE 0:
            TPWrite "perfect run: " \Num:=stats.good;
        DEFAULT:
            TPWrite "finished with faults: " \Num:=stats.bad;
        ENDTEST
    ERROR
        stats.bad := stats.bad + 1;
        MoveJ p_safe, v_fast, z_path, gripper;
        TPWrite "cycle aborted; parked safe";
    ENDPROC

    TRAP on_guard
        guard_tripped := TRUE;
        StopMove \Quick;
    ENDTRAP
ENDMODULE
