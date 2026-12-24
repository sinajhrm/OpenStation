MODULE Pulses
    ! Pulses, a delayed output, a group and an analog output.
    PROC main()
        PulseDO doBeep;
        PulseDO \PLength:=0.5, doFlash;
        SetDO \SDelay:=0.3, doLater, 1;
        WaitTime 1;
        PulseDO \High \PLength:=0.25, doFlash;
        SetGO goJob, 5;
        SetAO aoSpeed, 2.5;
        WaitTime 0.5;
    ENDPROC
ENDMODULE
