MODULE PickPlace01
    ! North-star demo PickAndPlace-01 (synthetic; docs/north-star.md).
    PERS tooldata tGripper := [TRUE, [[0, 0, 120], [1, 0, 0, 0]], [0.8, [0, 0, 50], [1, 0, 0, 0], 0, 0, 0]];
    TASK PERS wobjdata wobjPick := [FALSE, TRUE, "", [[350, -250, 120], [1, 0, 0, 0]], [[0, 0, 0], [1, 0, 0, 0]]];
    TASK PERS wobjdata wobjPlace := [FALSE, TRUE, "", [[350, 200, 120], [1, 0, 0, 0]], [[0, 0, 0], [1, 0, 0, 0]]];
    CONST robtarget pPickApp := [[50, 50, 80], [0, 1, 0, 0], [-1, 0, 1, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget pPick := [[50, 50, 0], [0, 1, 0, 0], [-1, 0, 1, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget pPlaceApp := [[60, 40, 80], [0, 1, 0, 0], [0, 0, 2, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget pPlace := [[60, 40, 0], [0, 1, 0, 0], [0, 0, 2, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    VAR intnum intSensor;
    VAR bool bExpectPart := FALSE;
    VAR num nUnexpected := 0;
    VAR num nFeedRetries := 0;

    PROC main()
        CONNECT intSensor WITH trSensor;
        ISignalDI diPartPresent, 1, intSensor;
        Reset doGripper;
        Pick;
        Place;
        IDelete intSensor;
    ENDPROC

    PROC Pick()
        MoveJ pPickApp, v1000, z20, tGripper \WObj:=wobjPick;
        MoveL pPick, v200, fine, tGripper \WObj:=wobjPick;
        WaitForPart;
        Set doGripper;
        WaitTime 0.3;
        MoveL pPickApp, v200, z20, tGripper \WObj:=wobjPick;
    ENDPROC

    PROC Place()
        MoveJ pPlaceApp, v1000, z20, tGripper \WObj:=wobjPlace;
        MoveL pPlace, v200, fine, tGripper \WObj:=wobjPlace;
        Reset doGripper;
        WaitTime 0.3;
        MoveL pPlaceApp, v200, fine, tGripper \WObj:=wobjPlace;
    ENDPROC

    PROC WaitForPart()
        nFeedRetries := 0;
        bExpectPart := TRUE;
        Set doFeedReq;
        WaitDI diPartPresent, 1 \MaxTime:=1;
        Reset doFeedReq;
        bExpectPart := FALSE;
    ERROR
        IF ERRNO = ERR_WAIT_MAXTIME AND nFeedRetries < 3 THEN
            nFeedRetries := nFeedRetries + 1;
            TPWrite "No part yet, waiting again, try "\Num:=nFeedRetries;
            RETRY;
        ENDIF
        RAISE;
    ENDPROC

    TRAP trSensor
        IF NOT bExpectPart THEN
            nUnexpected := nUnexpected + 1;
            TPWrite "Unexpected sensor signal, count "\Num:=nUnexpected;
        ENDIF
    ENDTRAP
ENDMODULE
