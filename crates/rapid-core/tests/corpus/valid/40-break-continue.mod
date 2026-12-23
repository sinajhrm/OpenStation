MODULE BreakContinue
    ! BREAK leaves the smallest enclosing loop; CONTINUE starts its next
    ! iteration (kernel 3HAC098388-001 §4.8, §4.9). Both are simple
    ! statements, so the compact IF form takes them as well. RobotWare 6
    ! has neither statement (see 47-rw6-break-instruction.mod).
    ! target: any
    ! target: 8.3
    VAR num reg1 := 0;
    VAR num found := 0;
    VAR num grid{3, 4};

    PROC first_over(num limit)
        WHILE TRUE DO
            Incr reg1;
            IF reg1 > limit THEN
                BREAK;
            ENDIF
        ENDWHILE
    ENDPROC

    PROC skip_large()
        ! The manual's own example: ABC prints for i = 1..5, DEF for 1..3.
        FOR i FROM 1 TO 5 DO
            TPWrite "ABC";
            IF i > 3 CONTINUE;
            TPWrite "DEF";
        ENDFOR
    ENDPROC

    PROC find_in_grid(num wanted)
        FOR row FROM 1 TO 3 DO
            FOR col FROM 1 TO 4 DO
                IF grid{row, col} = wanted THEN
                    found := row * 10 + col;
                    BREAK;
                ENDIF
            ENDFOR
            IF found > 0 BREAK;
        ENDFOR
    ENDPROC

    PROC main()
        first_over 3;
        skip_large;
        find_in_grid 7;
    ENDPROC
ENDMODULE
