MODULE CommentTorture
    ! Leading comment attached to the first declaration.

    ! Two comments in a row,
    ! both owned by the same data line.
    VAR num a := 1; ! trailing comment on a declaration

    ! A blank line above, a comment here, then a blank below.

    VAR num b := 2;

    PROC main() ! trailing on the routine header
        ! Comment as the only thing in an IF arm is not possible in RAPID,
        ! but comments between statements are.
        a := a + 1; ! bump a
        ! Between statements.
        b := b + a;

        IF a > b THEN
            ! Inside a THEN arm.
            a := 0;
        ELSE
            b := 0; ! trailing inside ELSE
        ENDIF

        WHILE a < 2 DO
            a := a + 1;
            ! Last thing in the loop body.
        ENDWHILE
    ENDPROC ! trailing on ENDPROC

    ! Comment between routines.

    PROC tail()
        a := 0;
    ENDPROC
ENDMODULE
! File-final comment after ENDMODULE.
