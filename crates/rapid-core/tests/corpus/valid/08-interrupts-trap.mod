MODULE InterruptsTrap
    VAR intnum sensor_int;
    VAR intnum timer_int;
    VAR intnum level_int;
    VAR num unexpected_hits := 0;

    PROC init_interrupts()
        CONNECT sensor_int WITH on_sensor;
        ISignalDI di_photo_eye, 1, sensor_int;

        CONNECT timer_int WITH on_timer;
        ITimer 60, timer_int;

        CONNECT level_int WITH on_level;
        ISignalAI ai_pressure, AIO_ABOVE_HIGH, 2.5, 2.0, 0.1, level_int;
    ENDPROC

    PROC main()
        init_interrupts;
        ISleep sensor_int;
        IWatch sensor_int;
        WaitTime 10;
        IDelete timer_int;
    ENDPROC

    TRAP on_sensor
        unexpected_hits := unexpected_hits + 1;
        TPWrite "photo eye fired unexpectedly";
    ENDTRAP

    TRAP on_timer
        TPWrite "one minute elapsed";
    ENDTRAP

    TRAP on_level
        TPWrite "pressure above threshold";
    ENDTRAP
ENDMODULE
