MODULE PlasmaCut01
    ! North-star demo PlasmaCut-01 (synthetic; docs/north-star.md).
    PERS tooldata tTorch := [TRUE, [[0, 0, 400], [1, 0, 0, 0]], [4, [0, 0, 180], [1, 0, 0, 0], 0, 0, 0]];
    CONST speeddata vCut := [40, 500, 5000, 1000];
    TASK PERS wobjdata wobjTable := [FALSE, TRUE, "", [[1200, -400, 700], [1, 0, 0, 0]], [[0, 0, 0], [1, 0, 0, 0]]];
    CONST robtarget pH1App := [[310, 355, 70], [0, 1, 0, 0], [-1, 0, 1, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget pH1 := [[310, 355, 10], [0, 1, 0, 0], [-1, 0, 1, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget pH1E0 := [[325, 355, 10], [0, 1, 0, 0], [-1, 0, 1, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget pH1E90 := [[310, 370, 10], [0, 1, 0, 0], [-1, 0, 1, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget pH1E180 := [[295, 355, 10], [0, 1, 0, 0], [-1, 0, 1, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget pH1E270 := [[310, 340, 10], [0, 1, 0, 0], [-1, 0, 1, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget pH2App := [[400, 350, 70], [0, 1, 0, 0], [-1, 0, 1, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget pH2 := [[400, 350, 10], [0, 1, 0, 0], [-1, 0, 1, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget pH2E0 := [[415, 350, 10], [0, 1, 0, 0], [-1, 0, 1, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget pH2E90 := [[400, 365, 10], [0, 1, 0, 0], [-1, 0, 1, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget pH2E180 := [[385, 350, 10], [0, 1, 0, 0], [-1, 0, 1, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget pH2E270 := [[400, 335, 10], [0, 1, 0, 0], [-1, 0, 1, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget pH3App := [[490, 355, 70], [0, 1, 0, 0], [-1, 0, 1, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget pH3 := [[490, 355, 10], [0, 1, 0, 0], [-1, 0, 1, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget pH3E0 := [[505, 355, 10], [0, 1, 0, 0], [-1, 0, 1, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget pH3E90 := [[490, 370, 10], [0, 1, 0, 0], [-1, 0, 1, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget pH3E180 := [[475, 355, 10], [0, 1, 0, 0], [-1, 0, 1, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget pH3E270 := [[490, 340, 10], [0, 1, 0, 0], [-1, 0, 1, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget pH4App := [[400, 450, 70], [0, 1, 0, 0], [0, 0, 2, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget pH4 := [[400, 450, 10], [0, 1, 0, 0], [0, 0, 2, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget pH4E0 := [[415, 450, 10], [0, 1, 0, 0], [0, 0, 2, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget pH4E90 := [[400, 465, 10], [0, 1, 0, 0], [0, 0, 2, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget pH4E180 := [[385, 450, 10], [0, 1, 0, 0], [0, 0, 2, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget pH4E270 := [[400, 435, 10], [0, 1, 0, 0], [0, 0, 2, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    VAR num nArcRetries := 0;

    PROC main()
        Hole1;
        Hole2;
        Hole3;
        Hole4;
    ENDPROC

    PROC Hole1()
        MoveJ pH1App, v1000, z10, tTorch \WObj:=wobjTable;
        MoveL pH1, v200, fine, tTorch \WObj:=wobjTable;
        TorchOn;
        MoveL pH1E0, vCut, fine, tTorch \WObj:=wobjTable;
        MoveC pH1E90, pH1E180, vCut, fine, tTorch \WObj:=wobjTable;
        MoveC pH1E270, pH1E0, vCut, fine, tTorch \WObj:=wobjTable;
        TorchOff;
        MoveL pH1App, v500, z10, tTorch \WObj:=wobjTable;
    ENDPROC

    PROC Hole2()
        MoveJ pH2App, v1000, z10, tTorch \WObj:=wobjTable;
        MoveL pH2, v200, fine, tTorch \WObj:=wobjTable;
        TorchOn;
        MoveL pH2E0, vCut, fine, tTorch \WObj:=wobjTable;
        MoveC pH2E90, pH2E180, vCut, fine, tTorch \WObj:=wobjTable;
        MoveC pH2E270, pH2E0, vCut, fine, tTorch \WObj:=wobjTable;
        TorchOff;
        MoveL pH2App, v500, z10, tTorch \WObj:=wobjTable;
    ENDPROC

    PROC Hole3()
        MoveJ pH3App, v1000, z10, tTorch \WObj:=wobjTable;
        MoveL pH3, v200, fine, tTorch \WObj:=wobjTable;
        TorchOn;
        MoveL pH3E0, vCut, fine, tTorch \WObj:=wobjTable;
        MoveC pH3E90, pH3E180, vCut, fine, tTorch \WObj:=wobjTable;
        MoveC pH3E270, pH3E0, vCut, fine, tTorch \WObj:=wobjTable;
        TorchOff;
        MoveL pH3App, v500, z10, tTorch \WObj:=wobjTable;
    ENDPROC

    PROC Hole4()
        MoveJ pH4App, v1000, z10, tTorch \WObj:=wobjTable;
        MoveL pH4, v200, fine, tTorch \WObj:=wobjTable;
        TorchOn;
        MoveL pH4E0, vCut, fine, tTorch \WObj:=wobjTable;
        MoveC pH4E90, pH4E180, vCut, fine, tTorch \WObj:=wobjTable;
        MoveC pH4E270, pH4E0, vCut, fine, tTorch \WObj:=wobjTable;
        TorchOff;
        MoveL pH4App, v500, z10, tTorch \WObj:=wobjTable;
    ENDPROC

    PROC TorchOn()
        nArcRetries := 0;
        Set doTorchOn;
        WaitDI diArcOk, 1 \MaxTime:=2;
    ERROR
        IF ERRNO = ERR_WAIT_MAXTIME THEN
            Reset doTorchOn;
            IF nArcRetries < 1 THEN
                nArcRetries := nArcRetries + 1;
                WaitTime 0.5;
                Set doTorchOn;
                RETRY;
            ENDIF
        ENDIF
        RAISE;
    ENDPROC

    PROC TorchOff()
        Reset doTorchOn;
        WaitDI diArcOk, 0;
    ENDPROC
ENDMODULE
