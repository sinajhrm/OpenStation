MODULE TaskLocalData
    ! Data-declaration prefixes (kernel 3HAC098388-001 §2.18, §2.23): LOCAL
    ! and TASK are module-level only; LOCAL and TASK persistents must be
    ! initialized, a system-global persistent may omit its value. TASK is not
    ! a reserved word (§2.4), so it also works as an ordinary name.
    TASK VAR num task_counter := 0;
    TASK PERS num task_total := 0;
    LOCAL PERS bool local_flag := FALSE;
    PERS num shared_level;
    LOCAL VAR num task := 1;

    PROC main()
        task_counter := task_counter + task;
        task_total := task_total + 1;
        local_flag := NOT local_flag;
        shared_level := task_total;
    ENDPROC
ENDMODULE
