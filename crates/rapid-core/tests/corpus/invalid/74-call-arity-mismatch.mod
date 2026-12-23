MODULE CallArityMismatch
    ! expect: 'move_to' takes 2 required arguments, but 1 was given
    PROC move_to(num x, num y)
        WaitTime x + y;
    ENDPROC

    PROC main()
        move_to 5;
    ENDPROC
ENDMODULE
