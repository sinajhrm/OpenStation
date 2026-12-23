MODULE BadStringEscape
    ! expect: lone backslash inside a string
    ! A lone backslash inside a string is invalid: write \\ or \xx (hex).
    CONST string broken := "back \ slash";
    PROC main()
    ENDPROC
ENDMODULE
