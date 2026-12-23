MODULE StrayChars
    ! expect: this character cannot start any RAPID token
    ! The # @ $ characters below cannot start any RAPID token.
    VAR num x := 1;
    PROC main()
        x := x # 2;
        x := @3;
        $
    ENDPROC
ENDMODULE
