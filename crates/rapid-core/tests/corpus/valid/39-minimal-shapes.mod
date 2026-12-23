MODULE MinimalShapes
    ! The smallest legal shapes of each declaration kind, in the kernel's
    ! order: type definitions, data, routines (§9.2).
    RECORD one_field
        num only;
    ENDRECORD

    VAR num untouched;

    PROC empty_body()
    ENDPROC

    PROC comment_only()
        ! Nothing but this comment.
    ENDPROC

    FUNC num forty_two()
        RETURN 42;
    ENDFUNC

    TRAP quiet
        RETURN;
    ENDTRAP

    PROC main()
        empty_body;
        comment_only;
        untouched := forty_two();
    ENDPROC
ENDMODULE
