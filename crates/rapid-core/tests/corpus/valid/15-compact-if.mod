MODULE CompactIf
    ! Compact IF verified: 3HAC16581-1 rev J p. 60 —
    ! "IF <conditional expression> ( <instruction> | <SMT>) ';'".
    VAR num n := 0;
    VAR intnum alarm_int;

    PROC check(num limit)
        IF n > limit RETURN;
        IF n = 1 GOTO done;
        IF n = 2 Set do_warn;
        IF n = 3 n := n + 100;
        IF n = 4 EXIT;
        IF n = 5 CONNECT alarm_int WITH on_alarm;
        done:
        n := 0;
    ENDPROC

    TRAP on_alarm
        n := 0;
    ENDTRAP

    PROC main()
        check 10;
    ENDPROC
ENDMODULE
