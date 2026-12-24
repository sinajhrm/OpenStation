MODULE DisableWindow
    ! Interrupts while disabled wait in the queue and run first in, first
    ! out at IEnable; a trap routine that waits keeps the next one queued;
    ! interrupts while asleep are dropped; after IWatch one runs during a
    ! wait at its own time.
    VAR intnum irEye;
    VAR num nHits := 0;
    PROC main()
        CONNECT irEye WITH trEye;
        ISignalDI diEye, 1, irEye;
        IDisable;
        WaitTime 1;
        IEnable;
        WaitTime 0.5;
        ISleep irEye;
        WaitTime 1;
        IWatch irEye;
        WaitTime 0.5;
        TPWrite "hits "\Num:=nHits;
    ENDPROC
    TRAP trEye
        nHits := nHits + 1;
        SetGO goHits, nHits;
        WaitTime 0.1;
    ENDTRAP
ENDMODULE
