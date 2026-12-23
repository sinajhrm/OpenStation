MODULE LocalPersUninitialized
    ! expect: LOCAL persistent 'kept' must be initialized
    ! Invalid: "Local and task global persistents must be initialized"
    ! (kernel 3HAC098388-001 §2.23); only system-global ones may omit it.
    LOCAL PERS num kept;
    PERS num shared;
ENDMODULE
