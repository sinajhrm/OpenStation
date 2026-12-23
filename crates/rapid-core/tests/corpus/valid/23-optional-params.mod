MODULE OptionalParams
    VAR num slot_count := 0;
    VAR num speed_used := 0;
    VAR string last_mode := "";

    ! Required, two optional groups (one with | alternatives), and a switch.
    PROC feed(num slot, \num speed | string mode, \switch fast)
        slot_count := slot;
        last_mode := "default";
    ENDPROC

    PROC adjust(INOUT num target, VAR num raw, \num gain)
        raw := raw + 1;
        target := raw * 2;
    ENDPROC

    PROC main()
        feed 1;
        feed 2 \speed:=800;
        feed 3 \mode:="gentle";
        feed 4 \fast;
        feed 5 \speed:=1200 \fast;

        adjust speed_used, slot_count;
        adjust speed_used, slot_count \gain:=3;
    ENDPROC
ENDMODULE
