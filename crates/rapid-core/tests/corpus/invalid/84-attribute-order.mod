MODULE AttributeOrder (NOSTEPIN, SYSMODULE)
    ! expect: write SYSMODULE before NOSTEPIN
    ! Invalid: "If present, attributes must be specified in table order"
    ! — SYSMODULE, NOVIEW, NOSTEPIN, VIEWONLY, READONLY (kernel
    ! 3HAC098388-001 §9.2).
    VAR num n := 0;
ENDMODULE
