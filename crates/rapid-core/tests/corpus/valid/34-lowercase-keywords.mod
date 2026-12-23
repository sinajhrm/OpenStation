module LowercaseKeywords
    ! RAPID keywords are case-insensitive; this file spells them lower/mixed.
    var num counter := 0;
    Const num Limit := 4;

    proc bump(num amount)
        counter := counter + amount;
    endproc

    Proc main()
        while counter < Limit do
            bump 1;
        endwhile
        if counter = Limit then
            tpwrite "reached limit" \num:=counter;
        Else
            tpwrite "unexpected";
        endif
        For k From 1 To 2 Do
            bump k;
        EndFor
    endproc
endmodule
