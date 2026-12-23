MODULE LocalShadowing
    LOCAL VAR num counter := 0;
    LOCAL CONST num step_size := 2;
    VAR num total := 0;

    LOCAL PROC tick()
        counter := counter + step_size;
    ENDPROC

    LOCAL FUNC num doubled(num counter)
        ! The parameter shadows the module-level counter (A9).
        RETURN counter * 2;
    ENDFUNC

    PROC main()
        VAR num total;
        ! This local total shadows the module-level one.
        total := 0;
        tick;
        tick;
        total := doubled(counter);
        FOR counter FROM 1 TO 3 DO
            ! The FOR counter shadows the module data inside the loop.
            total := total + counter;
        ENDFOR
        TPWrite "local total: " \Num:=total;
    ENDPROC
ENDMODULE
