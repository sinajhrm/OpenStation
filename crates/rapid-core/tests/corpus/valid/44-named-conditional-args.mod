MODULE NamedConditionalArgs
    ! Named required arguments and conditional arguments (kernel
    ! 3HAC098388-001 §3.11, §4.6). Required arguments bind in parameter
    ! order with or without their names; '\name ? param' passes an optional
    ! argument on exactly when the caller's optional parameter is present.
    VAR num last := 0;

    FUNC num polar_x(num dist, num angle)
        RETURN dist * Cos(angle);
    ENDFUNC

    FUNC num dist(pos pnt \pos base)
        IF Present(base) THEN
            RETURN VectMagn(pnt - base);
        ENDIF
        RETURN VectMagn(pnt);
    ENDFUNC

    PROC glue(\switch on | switch off, num amount)
        IF Present(on) THEN
            last := amount;
        ENDIF
    ENDPROC

    PROC measure(pos p \pos b \switch fast)
        last := dist(p \base ? b);
        glue \on ? fast, 1;
    ENDPROC

    PROC main()
        last := polar_x(3.937, 0.785398);
        last := polar_x(dist := 3.937, angle := 0.785398);
        glue \off, amount := 2;
        measure [1, 2, 3] \b := [0, 0, 0];
    ENDPROC
ENDMODULE
