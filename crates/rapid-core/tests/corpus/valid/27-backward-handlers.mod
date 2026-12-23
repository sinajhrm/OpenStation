MODULE BackwardHandlers
    ! BACKWARD sections define how a procedure behaves when the program is
    ! stepped backwards; motion there mirrors the forward path.
    CONST robtarget p_a := [[500, -50, 300], [0, 0, 1, 0], [0, 0, 0, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget p_b := [[500, 50, 300], [0, 0, 1, 0], [0, 0, 0, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    PERS tooldata pen := [TRUE, [[0, 0, 60], [1, 0, 0, 0]], [0.2, [0, 0, 20], [1, 0, 0, 0], 0, 0, 0]];

    PROC stroke()
        MoveL p_a, v200, z1, pen;
        MoveL p_b, v200, fine, pen;
    BACKWARD
        MoveL p_b, v200, fine, pen;
        MoveL p_a, v200, z1, pen;
    ENDPROC

    PROC retreat()
        MoveJ Offs(p_a, 0, 0, 120), v1000, z20, pen;
    BACKWARD
        ! Intentionally empty: no backward motion for the retreat.
    UNDO
        Reset do_marker;
    ENDPROC

    PROC main()
        Set do_marker;
        stroke;
        retreat;
        Reset do_marker;
    ENDPROC
ENDMODULE
