MODULE ComputedValueProjection
    ! expect: element/component access on a computed value is not supported
    VAR num z_now := 0;

    PROC main()
        ! Component access on a function result is not lowerable (ADR-006):
        ! assign the result to a variable first.
        z_now := CRobT().trans.z;
    ENDPROC
ENDMODULE
