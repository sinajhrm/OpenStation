MODULE Handshake
    ! A gripper handshake: close, wait for the sensor, open, wait again.
    PROC main()
        SetDO doGrip, 1;
        WaitDI diGripClosed, 1;
        WaitTime 0.25;
        SetDO doGrip, 0;
        WaitDI diGripClosed, 0;
        TPWrite "handshake done";
    ENDPROC
ENDMODULE
