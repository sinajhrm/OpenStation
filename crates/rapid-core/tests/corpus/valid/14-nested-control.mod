MODULE NestedControl
    VAR num total := 0;
    VAR num grid{4,4};

    PROC main()
        FOR r FROM 1 TO 4 DO
            FOR c FROM 1 TO 4 DO
                IF grid{r,c} > 0 THEN
                    WHILE grid{r,c} > 0 DO
                        grid{r,c} := grid{r,c} - 1;
                        total := total + 1;
                    ENDWHILE
                ELSE
                    TEST c
                    CASE 1:
                        total := total - 1;
                    CASE 2, 3:
                        IF r = c THEN
                            total := total + 10;
                        ENDIF
                    DEFAULT:
                        IF r > c total := total + 1;
                    ENDTEST
                ENDIF
            ENDFOR
        ENDFOR
    ENDPROC
ENDMODULE
