MODULE CalibData (SYSMODULE, NOSTEPIN, VIEWONLY)
    ! Attribute combination as printed in the manual's own module examples
    ! (3HAC16581-1 rev J, p. 330 and the MySysModule example).
    TASK PERS num joint_offset := 0.42;
    TASK PERS num belt_scale := 1.0015;
    LOCAL CONST num calib_version := 3;

    LOCAL FUNC num corrected(num raw)
        RETURN raw * belt_scale + joint_offset;
    ENDFUNC

    PROC report_calibration()
        TPWrite "calibration v" \Num:=calib_version;
        TPWrite "corrected(100) = " \Num:=corrected(100);
    ENDPROC
ENDMODULE
