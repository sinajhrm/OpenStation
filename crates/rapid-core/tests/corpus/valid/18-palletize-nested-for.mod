MODULE Palletize
    CONST robtarget p_corner := [[400, 200, 120], [0, 0, 1, 0], [0, 0, 0, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST num pitch_x := 60;
    CONST num pitch_y := 45;
    CONST num layer_h := 30;
    PERS tooldata vac_tool := [TRUE, [[0, 0, 90], [1, 0, 0, 0]], [0.6, [0, 0, 40], [1, 0, 0, 0], 0, 0, 0]];
    VAR num placed := 0;

    PROC place_box(num col, num row, num layer)
        MoveJ Offs(p_corner, col * pitch_x, row * pitch_y, layer * layer_h + 80), v1000, z20, vac_tool;
        MoveL Offs(p_corner, col * pitch_x, row * pitch_y, layer * layer_h), v200, fine, vac_tool;
        Reset do_vacuum;
        WaitTime 0.3;
        MoveL Offs(p_corner, col * pitch_x, row * pitch_y, layer * layer_h + 80), v500, z10, vac_tool;
        placed := placed + 1;
    ENDPROC

    PROC main()
        FOR layer FROM 0 TO 2 DO
            FOR row FROM 0 TO 3 DO
                FOR col FROM 0 TO 4 DO
                    place_box col, row, layer;
                ENDFOR
            ENDFOR
        ENDFOR
        TPWrite "boxes placed: " \Num:=placed;
    ENDPROC
ENDMODULE
