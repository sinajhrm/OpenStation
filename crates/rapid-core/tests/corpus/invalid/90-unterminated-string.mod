MODULE BadString
    ! expect: string is not closed before the end of the line
    PROC main()
        TPWrite "this string never closes;
    ENDPROC
ENDMODULE
