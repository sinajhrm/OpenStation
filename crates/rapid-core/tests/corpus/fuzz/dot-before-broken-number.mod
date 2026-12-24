! fuzz: I4 the formatter wrote "p.2P", which re-lexes as the name p and the
! fuzz: broken number .2P; a dot now keeps its distance from broken numbers
! fuzz: as from numbers (format.rs).
p. 2P
