MODULE ProcsAndFuncs
    VAR num result := 0;
    VAR num buffer{5};

    LOCAL PROC log_value(num value)
        TPWrite "value: " \Num:=value;
    ENDPROC

    PROC scale(num factor, INOUT num target)
        target := target * factor;
    ENDPROC

    PROC pick(num slot \switch high, \num speed_override)
        log_value slot;
    ENDPROC

    LOCAL FUNC num square(num x)
        RETURN x * x;
    ENDFUNC

    FUNC bool in_range(num value, num low, num high)
        RETURN value >= low AND value <= high;
    ENDFUNC

    FUNC num sum_buffer()
        VAR num acc := 0;
        FOR i FROM 1 TO 5 DO
            acc := acc + buffer{i};
        ENDFOR
        RETURN acc;
    ENDFUNC

    PROC main()
        result := square(6);
        scale 2, result;
        pick 3 \high;
        pick 4 \speed_override:=50;
        IF in_range(result, 0, 100) THEN
            log_value result;
        ENDIF
    ENDPROC
ENDMODULE
