MODULE StringEscapes
    ! Verified: "" embeds a quote, \\ embeds a backslash, and \xx (two hex
    ! digits) is a character code (3HAC098388-001 §2.7; also 3HAC16581-1
    ! rev J, section 3.57 string).
    CONST string quoted := "This string contains a ""character";
    CONST string slashed := "This string contains a \\ character";
    CONST string path_like := "flp1:\\logs\\cycle.txt";
    CONST string with_cr := "line1\0D\0Aline2";

    PROC main()
        TPWrite quoted;
        TPWrite slashed;
    ENDPROC
ENDMODULE
