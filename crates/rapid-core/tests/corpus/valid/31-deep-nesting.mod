MODULE DeepNesting
    VAR num hits := 0;
    VAR num misses := 0;

    PROC main()
        FOR a FROM 1 TO 2 DO
            FOR b FROM 1 TO 2 DO
                WHILE hits < a * b DO
                    IF a = b THEN
                        TEST hits
                        CASE 0:
                            IF misses = 0 THEN
                                hits := hits + 1;
                            ELSE
                                FOR c FROM 1 TO misses DO
                                    hits := hits + c;
                                ENDFOR
                            ENDIF
                        CASE 1, 2:
                            WHILE misses < hits DO
                                misses := misses + 1;
                                IF misses > 4 GOTO bail;
                            ENDWHILE
                        DEFAULT:
                            hits := hits + 1;
                        ENDTEST
                    ELSEIF a > b THEN
                        hits := hits + 1;
                    ELSE
                        misses := misses + 1;
                        IF misses > 6 GOTO bail;
                    ENDIF
                    hits := hits + 1;
                ENDWHILE
            ENDFOR
        ENDFOR
        bail:
        TPWrite "hits" \Num:=hits;
        TPWrite "misses" \Num:=misses;
    ENDPROC
ENDMODULE
