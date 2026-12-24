MODULE TimerTraps
    ! A cyclic timer counts and pulses an output until it is deleted; a
    ! single timer fires once.
    VAR intnum irTick;
    VAR intnum irOnce;
    VAR num nTicks := 0;
    PROC main()
        CONNECT irTick WITH trTick;
        CONNECT irOnce WITH trOnce;
        ITimer \Single, 0.1, irOnce;
        ITimer 0.25, irTick;
        WaitTime 0.9;
        IDelete irTick;
        WaitTime 0.5;
        TPWrite "ticks "\Num:=nTicks;
    ENDPROC
    TRAP trTick
        nTicks := nTicks + 1;
        PulseDO \PLength:=0.05, doTick;
    ENDTRAP
    TRAP trOnce
        SetDO doOnce, 1;
        TPWrite "once "\Num:=INTNO;
    ENDTRAP
ENDMODULE
