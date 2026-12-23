MODULE Latin1Names
    ! Identifiers may use the ISO 8859-1 letters (kernel 3HAC098388-001 §2.1,
    ! §2.3), and names are case-insensitive with accented letters included:
    ! LÄNGD is längd, år is ÅR.
    VAR num längd := 0;
    VAR string hälsning := "hej";
    CONST num ÅR := 2026;

    PROC räkna(num öka)
        längd := LÄNGD + öka;
    ENDPROC

    PROC main()
        räkna år - 2000;
        TPWrite hälsning;
    ENDPROC
ENDMODULE
