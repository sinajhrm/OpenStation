MODULE TestOnStrings
    VAR string command := "load";
    VAR num executed := 0;
    VAR bool shutting_down := FALSE;

    PROC dispatch(string cmd)
        TEST cmd
        CASE "load", "reload":
            executed := executed + 1;
            TPWrite "loading";
        CASE "run":
            executed := executed + 1;
            TPWrite "running";
        CASE "stop", "halt", "quit":
            shutting_down := TRUE;
        DEFAULT:
            TPWrite "unknown command: " + cmd;
        ENDTEST
    ENDPROC

    PROC main()
        dispatch command;
        dispatch "run";
        dispatch "quit";
        IF shutting_down AND executed = 2 THEN
            TPWrite "clean shutdown";
        ENDIF
    ENDPROC
ENDMODULE
