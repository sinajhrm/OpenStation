MODULE IdentifierTooLong
    ! expect: this name is 33 characters long, but RAPID allows at most 32
    ! Invalid: "The maximum length of an identifier is 32 characters"
    ! (kernel 3HAC098388-001 §2.3). This name has 33.
    VAR num a_name_of_thirty_three_characters := 0;
ENDMODULE
