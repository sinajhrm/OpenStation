MODULE ControlFlow
    VAR num n := 0;
    VAR num total := 0;
    VAR string state := "start";

    PROC main()
        IF n < 0 THEN
            state := "negative";
        ELSEIF n = 0 THEN
            state := "zero";
        ELSE
            state := "positive";
        ENDIF

        WHILE n < 10 DO
            n := n + 1;
            IF n = 7 GOTO skip;
        ENDWHILE

        skip:
        FOR i FROM 1 TO 10 DO
            total := total + i;
        ENDFOR

        FOR k FROM 10 TO 0 STEP -2 DO
            total := total - 1;
        ENDFOR

        TEST n
        CASE 1, 2, 3:
            state := "small";
        CASE 7:
            state := "lucky";
        DEFAULT:
            state := "other";
        ENDTEST

        WaitTime 0.5;
        IF state = "lucky" THEN
            RETURN;
        ENDIF
        EXIT;
    ENDPROC
ENDMODULE
