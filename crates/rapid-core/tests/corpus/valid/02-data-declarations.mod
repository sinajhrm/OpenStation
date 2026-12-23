MODULE DataDecls
    ! Scalar declarations with the three storage classes.
    VAR num counter := 0;
    VAR bool ready := FALSE;
    VAR string msg := "idle";
    PERS num cycle_count := 1234;
    CONST num max_speed := 1500;
    CONST bool debug := TRUE;

    ! Arrays: dimensions in braces, aggregates in brackets.
    VAR num samples{10};
    VAR num grid{3,4};
    CONST num offsets{3} := [0, 12.5, 25];

    ! Geometric records.
    CONST pos origin := [0, 0, 0];
    CONST orient straight := [1, 0, 0, 0];
    CONST pose frame1 := [[100, 200, 300], [1, 0, 0, 0]];

    LOCAL VAR num internal_only := 7;

    PROC main()
        counter := counter + 1;
        samples{1} := 0.5;
        grid{2,3} := samples{1} * 2;
        msg := "running";
    ENDPROC
ENDMODULE
