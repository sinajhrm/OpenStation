MODULE IoSignals
    ! Signal values are read/written through the I/O instructions; the
    ! signals themselves (do_gripper, di_part_present, ...) come from the
    ! system configuration.

    PROC main()
        Set do_gripper;
        Reset do_gripper;
        InvertDO do_blink;

        ! Wait for a digital input to reach a value.
        WaitDI di_part_present, 1;
        WaitDI di_cell_clear, 0 \MaxTime:=5;

        ! Wait for a digital output.
        WaitDO do_gripper, 1;

        SetDO do_lamp, 1;
        SetDO \SDelay:=0.2, do_valve, 0;

        WaitTime 1.5;
        WaitTime \InPos, 0;
    ENDPROC
ENDMODULE
