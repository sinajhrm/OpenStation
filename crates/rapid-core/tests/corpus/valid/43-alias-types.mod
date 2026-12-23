MODULE AliasTypes
    ! Alias definitions (kernel 3HAC098388-001 §2.15): an alias is equal to
    ! its base type and only classifies objects. Type definitions come
    ! first in a module (§9.2).
    ALIAS num level;
    LOCAL ALIAS string label;

    CONST level low := 2.5;
    CONST level high := 4.0;
    VAR level current := 0;
    VAR label tank_name := "tank";

    FUNC bool in_band(level value)
        RETURN value >= low AND value <= high;
    ENDFUNC

    PROC main()
        current := 3;
        IF in_band(current) THEN
            TPWrite tank_name;
        ENDIF
    ENDPROC
ENDMODULE
