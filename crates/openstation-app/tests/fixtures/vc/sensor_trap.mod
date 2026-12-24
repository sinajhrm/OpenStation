MODULE SensorTrap
    ! A photo eye interrupts a linear move: its trap routine runs at the
    ! eye's time while the robot keeps moving, sets a lamp and writes
    ! INTNO. The tool, the work object and the targets are copied from the
    ! sample backup and its tests.
    PERS tooldata tTorch:=[TRUE,[[0,0,300],[1,0,0,0]],[3,[0,0,120],[1,0,0,0],0,0,0]];
    TASK PERS wobjdata wTable:=[FALSE,TRUE,"",[[1300,-250,500],[1,0,0,0]],[[0,0,0],[1,0,0,0]]];
    CONST robtarget pA:=[[100,100,50],[0,0,1,0],[0,0,0,0],[9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]];
    CONST robtarget pB:=[[300,300,50],[0,0,1,0],[0,0,0,0],[9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]];
    VAR intnum irEye;
    VAR num nTrap := 0;
    PROC main()
        MoveJ pA,v1000,fine,tTorch\WObj:=wTable;
        CONNECT irEye WITH trEye;
        ISignalDI diPhotoEye, 1, irEye;
        MoveL pB,v100,fine,tTorch\WObj:=wTable;
        IDelete irEye;
        TPWrite "traps "\Num:=nTrap;
    ENDPROC
    TRAP trEye
        nTrap := nTrap + 1;
        SetDO doLamp, 1;
        TPWrite "eye "\Num:=INTNO;
    ENDTRAP
ENDMODULE
