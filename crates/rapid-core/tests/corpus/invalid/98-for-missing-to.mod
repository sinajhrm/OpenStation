MODULE ForMissingTo
    ! expect: missing TO <end value> after the FOR loop's FROM value (kernel §4.18) — found 'DO'
    VAR num acc := 0;

    PROC main()
        FOR i FROM 1 DO
            acc := acc + i;
        ENDFOR
    ENDPROC
ENDMODULE
