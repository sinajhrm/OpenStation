MODULE TargetsAndTools
    ! Motion-related data records with full aggregate literals.
    PERS tooldata gripper := [TRUE, [[0, 0, 115], [1, 0, 0, 0]], [0.8, [0, 0, 50], [1, 0, 0, 0], 0, 0, 0]];
    PERS wobjdata fixture1 := [FALSE, TRUE, "", [[800, 0, 600], [1, 0, 0, 0]], [[0, 0, 0], [1, 0, 0, 0]]];
    PERS loaddata part_load := [2.5, [0, 0, 40], [1, 0, 0, 0], 0, 0, 0];

    CONST robtarget p_home := [[600, 0, 800], [0, 0, 1, 0], [0, 0, 0, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget p_pick := [[650.5, -120.25, 412], [0, 0.7071, 0.7071, 0], [-1, 0, -1, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST jointtarget j_sync := [[0, -30, 30, 0, 90, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];

    CONST speeddata v_approach := [250, 500, 5000, 1000];
    CONST zonedata z_tight := [FALSE, 0.3, 0.3, 0.3, 0.03, 0.3, 0.03];

    PROC main()
        ! Data-only module: nothing to execute.
    ENDPROC
ENDMODULE
