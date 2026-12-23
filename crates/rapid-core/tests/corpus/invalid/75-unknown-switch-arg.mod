MODULE UnknownSwitchArg
    ! expect: 'feed' has no optional parameter '\turbo'
    PROC feed(num slot, \num speed)
        WaitTime slot;
    ENDPROC

    PROC main()
        feed 1 \turbo;
    ENDPROC
ENDMODULE
