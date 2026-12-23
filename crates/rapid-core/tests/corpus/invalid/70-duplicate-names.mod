MODULE DuplicateNames
    ! expect: 'Thing' is already declared in this module as a variable
    ! expect: 'amount' is already a parameter or local of 'work'
    VAR num thing := 1;
    VAR num Thing := 2;

    PROC work(num amount)
        VAR num amount;
        amount := 0;
    ENDPROC
ENDMODULE
