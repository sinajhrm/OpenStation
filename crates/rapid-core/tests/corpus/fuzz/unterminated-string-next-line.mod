! fuzz: I4 after an unterminated string the formatter joined the next line
! fuzz: onto it, where re-lexing reads it into the string, so a second format
! fuzz: changed the text again; that line end is now kept (format.rs).
"
a;
b
