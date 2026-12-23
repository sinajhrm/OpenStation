MODULE ConditionalArgRequired
    ! expect: must name an optional parameter of the calling routine (kernel §3.11) — 'speed' is a required parameter
    ! Invalid: in a conditional argument '\name ? param', "the specified
    ! parameter must be optional" (kernel 3HAC098388-001 §3.11); 'speed'
    ! is a required parameter of move_to.
    PROC log_move(\num speed)
    ENDPROC

    PROC move_to(num speed)
        log_move \speed ? speed;
    ENDPROC
ENDMODULE
