MODULE MathHelpers
    CONST num deg_per_rev := 360;
    VAR num angle := 0;
    VAR num reach := 0;
    VAR pos v1 := [1, 0, 0];
    VAR pos v2 := [0, 1, 0];
    VAR num dot := 0;

    FUNC num wrap_angle(num a)
        VAR num r;
        r := a MOD deg_per_rev;
        IF r < 0 THEN
            r := r + deg_per_rev;
        ENDIF
        RETURN r;
    ENDFUNC

    FUNC num hypot2(num x, num y)
        RETURN Abs(x) * Abs(x) + Abs(y) * Abs(y);
    ENDFUNC

    PROC main()
        angle := wrap_angle(-450);
        reach := hypot2(Cos(angle), Sin(angle));
        dot := v1.x * v2.x + v1.y * v2.y + v1.z * v2.z;
        IF ATan(1) > 44 AND ATan(1) < 46 THEN
            TPWrite "atan sane";
        ENDIF
        TPWrite "angle " \Num:=Round(angle \Dec:=1);
        TPWrite "trunc " \Num:=Trunc(reach \Dec:=0);
    ENDPROC
ENDMODULE
