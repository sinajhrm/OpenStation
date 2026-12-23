MODULE DeclarationOrder
    ! expect: data declaration 'n' comes after routines
    ! Invalid: "The body of a module declaration contains a sequence of data
    ! declarations followed by a sequence of routine declarations" (kernel
    ! 3HAC098388-001 §9.2) — this data declaration follows a routine.
    PROC main()
        n := n + 1;
    ENDPROC

    VAR num n := 0;
ENDMODULE
