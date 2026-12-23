MODULE RecordsNested
    ! Records whose components are themselves record-typed (pos/orient come
    ! from the system type pool; slot_info is local to this module).
    RECORD grip_spec
        num force;
        num width;
    ENDRECORD

    RECORD slot_info
        pos corner;
        orient approach;
        grip_spec grip;
        num depth;
    ENDRECORD

    VAR slot_info slots{4};
    VAR slot_info current;
    LOCAL VAR num best := 0;

    PROC main()
        current.corner := [100, 50, 0];
        current.approach := [0, 0, 1, 0];
        current.grip.force := 20;
        current.grip.width := 55.5;
        current.depth := 12;

        slots{1} := current;
        slots{2}.grip.force := current.grip.force * 1.5;
        slots{2}.corner.z := slots{1}.corner.z + current.depth;

        IF slots{2}.grip.force > slots{1}.grip.force THEN
            best := 2;
        ELSE
            best := 1;
        ENDIF
        TPWrite "best slot: " \Num:=best;
    ENDPROC
ENDMODULE
