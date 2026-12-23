MODULE ArrayMatrix
    VAR num grid{3, 4};
    VAR num cube{2, 2, 2};
    VAR num row_sums{3};
    CONST num rows := 3;
    CONST num cols := 4;

    PROC fill_grid(VAR num m{*,*}, num base)
        FOR r FROM 1 TO rows DO
            FOR c FROM 1 TO cols DO
                m{r, c} := base + r * 10 + c;
            ENDFOR
        ENDFOR
    ENDPROC

    FUNC num sum_row(VAR num m{*,*}, num r)
        VAR num acc := 0;
        FOR c FROM 1 TO cols DO
            acc := acc + m{r, c};
        ENDFOR
        RETURN acc;
    ENDFUNC

    PROC main()
        fill_grid grid, 100;
        FOR r FROM 1 TO rows DO
            row_sums{r} := sum_row(grid, r);
        ENDFOR
        cube{1, 1, 1} := row_sums{1};
        cube{2, 2, 2} := cube{1, 1, 1} * 2;
        TPWrite "first row sum: " \Num:=row_sums{1};
    ENDPROC
ENDMODULE
