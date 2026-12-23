MODULE InitTypeMismatch
    ! expect: 'speed' is declared num, but its initializer is a bool
    ! expect: 'ready' is declared bool, but its initializer is a string
    VAR num speed := TRUE;
    VAR bool ready := "yes";

    PROC main()
        WaitTime speed;
    ENDPROC
ENDMODULE
