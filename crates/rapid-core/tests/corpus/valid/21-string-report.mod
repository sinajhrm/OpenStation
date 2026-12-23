MODULE StringReport
    VAR string report := "";
    VAR string chunk := "";
    VAR num total := 0;
    VAR num i := 0;

    FUNC string fmt_pair(string label, num value)
        RETURN label + "=" + NumToStr(value, 2);
    ENDFUNC

    PROC main()
        report := fmt_pair("x", 12.345) + " " + fmt_pair("y", -0.5);
        total := StrLen(report);
        TPWrite "report length: " \Num:=total;

        ! Walk the report three characters at a time.
        i := 1;
        WHILE i + 2 <= total DO
            chunk := StrPart(report, i, 3);
            IF chunk = "x=1" THEN
                TPWrite "found x prefix at " \Num:=i;
            ENDIF
            i := i + 3;
        ENDWHILE

        ! Exponent formatting of a large value.
        report := NumToStr(123456.789, 3 \Exp);
        TPWrite report;
    ENDPROC
ENDMODULE
