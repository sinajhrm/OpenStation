MODULE ForVariableAssigned
    ! expect: 'i' is the FOR loop variable — it is read-only inside the loop
    ! Invalid: the FOR loop variable "is readonly, that is cannot be updated
    ! by the statements of the for loop" (kernel 3HAC098388-001 §4.18).
    PROC main()
        FOR i FROM 1 TO 10 DO
            IF i = 5 THEN
                i := 9;
            ENDIF
        ENDFOR
    ENDPROC
ENDMODULE
