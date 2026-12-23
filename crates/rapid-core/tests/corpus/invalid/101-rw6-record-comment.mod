MODULE Rw6RecordComment
    ! target: 6.10.01
    ! expect: a comment on its own line inside a RECORD, other than just before ENDRECORD, is not supported by RobotWare 6.10.01 (IRC5)
    ! Invalid for RobotWare 6.07 and later: "In a record definition, it is
    ! not allowed to have a comment in a separate line unless it is the
    ! last line" (kernel 3HAC050946-001 rev L §2.10 p. 28, §2.14 p. 33).
    RECORD cut_job
        ! the piercing height comes first
        num pierce_height;
        num cut_height; ! a trailing comment is allowed
        ! and so is one on the last line
    ENDRECORD
ENDMODULE
