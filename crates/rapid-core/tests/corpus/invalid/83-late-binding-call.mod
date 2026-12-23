MODULE LateBindingCall
    ! expect: found '%'
    VAR string proc_name := "beep";

    PROC main()
        ! Late-binding procedure calls are not supported yet; this must be a
        ! clear diagnostic, never a silent misparse.
        %proc_name%;
    ENDPROC
ENDMODULE
