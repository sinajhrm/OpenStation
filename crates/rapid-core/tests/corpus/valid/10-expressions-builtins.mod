MODULE ExpressionsBuiltins
    CONST num pi_ish := 3.14159;
    VAR num a := 12.5;
    VAR num b := -3;
    VAR num r := 0;
    VAR bool flag := FALSE;
    VAR string name := "part";
    VAR string label := "";
    VAR pos p := [100, 0, 50];
    VAR robtarget t1 := [[600, 0, 500], [0, 0, 1, 0], [0, 0, 0, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    VAR robtarget t2 := [[0, 0, 0], [1, 0, 0, 0], [0, 0, 0, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    VAR orient o1 := [1, 0, 0, 0];

    PROC main()
        ! Arithmetic, integer division, modulo, precedence with parentheses.
        r := a * 2 + b / 4 - 1;
        r := (a + b) * (a - b);
        r := 17 DIV 5;
        r := 17 MOD 5;
        r := -a + +b;

        ! Logical operators.
        flag := (a > 0 AND b < 0) OR NOT (r = 0) XOR FALSE;

        ! Numeric builtins.
        r := Abs(b) + Round(pi_ish \Dec:=2) + Trunc(a);
        r := Sin(30) + Cos(60) + ATan(1);

        ! String expressions and builtins.
        label := name + "_" + NumToStr(r, 0);
        r := StrLen(label);
        IF StrPart(label, 1, 4) = "part" THEN
            flag := TRUE;
        ENDIF

        ! Pose and target arithmetic builtins.
        t2 := Offs(t1, 0, 0, 25);
        t2 := RelTool(t1, 0, 0, 100 \Rz:=45);
        r := EulerZYX(\X, o1);
        p.x := p.x + 1;
        p.z := t1.trans.z;
    ENDPROC
ENDMODULE
