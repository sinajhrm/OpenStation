MODULE AliasOfAlias
    ! expect: 'level' is itself an alias type
    ! Invalid: "One alias type cannot be defined upon another alias type"
    ! (kernel 3HAC098388-001 §2.15).
    ALIAS num level;
    ALIAS level sublevel;

    VAR sublevel depth := 0;
ENDMODULE
