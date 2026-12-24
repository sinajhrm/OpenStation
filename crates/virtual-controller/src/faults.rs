//! Runtime faults a program can recover from in an error handler.
//!
//! The variants are neutral: they name what went wrong, not how a
//! language spells it. The RAPID error constant of each fault (for
//! example `ERR_DIVZERO`), its number and its message live in
//! `rapid_sys.rs` (ADR on RAPID system instructions, decision of record
//! D3). Faults that no documented error constant covers (an unreachable
//! target, an unsupported instruction, a type error) are not here: they
//! end the run.

/// A fault an error handler can catch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Fault {
    /// A division (or an integer division or remainder) by zero.
    DivisionByZero,
    /// An operand that must be an integer is not.
    NotInteger,
    /// An array index outside the array.
    IndexOutOfBounds,
    /// An optional parameter that was not passed is used.
    ArgumentNotPresent,
    /// A function reached its end without returning a value.
    FunctionWithoutReturn,
    /// An error number a program raises is outside the allowed range.
    IllegalRaise,
    /// A wait ran past its maximum time.
    WaitTimeout,
    /// More retries than the configured limit.
    RetryLimit,
    /// An argument value outside its allowed range.
    ArgumentValue,
    /// An analog output value outside the signal's limits.
    AnalogLimit,
    /// A group output value outside the group's range.
    GroupLimit,
    /// An interrupt variable that is already connected.
    InterruptAlreadyConnected,
    /// No interrupt number is left.
    NoMoreInterrupts,
    /// An interrupt number that is not known.
    UnknownInterrupt,
    /// A safe interrupt cannot be put to sleep.
    InterruptIsSafe,
}

impl Fault {
    /// Every fault, in declaration order.
    pub const ALL: [Fault; 15] = [
        Fault::DivisionByZero,
        Fault::NotInteger,
        Fault::IndexOutOfBounds,
        Fault::ArgumentNotPresent,
        Fault::FunctionWithoutReturn,
        Fault::IllegalRaise,
        Fault::WaitTimeout,
        Fault::RetryLimit,
        Fault::ArgumentValue,
        Fault::AnalogLimit,
        Fault::GroupLimit,
        Fault::InterruptAlreadyConnected,
        Fault::NoMoreInterrupts,
        Fault::UnknownInterrupt,
        Fault::InterruptIsSafe,
    ];
}

#[cfg(test)]
mod tests {
    use super::Fault;

    #[test]
    fn all_lists_every_fault_once() {
        let mut seen = std::collections::HashSet::new();
        for f in Fault::ALL {
            assert!(seen.insert(f), "{f:?} twice");
        }
        // A new variant must be added to ALL: this match fails to compile
        // when a variant is missing from it, and the count pins ALL.
        let count = |f: Fault| match f {
            Fault::DivisionByZero
            | Fault::NotInteger
            | Fault::IndexOutOfBounds
            | Fault::ArgumentNotPresent
            | Fault::FunctionWithoutReturn
            | Fault::IllegalRaise
            | Fault::WaitTimeout
            | Fault::RetryLimit
            | Fault::ArgumentValue
            | Fault::AnalogLimit
            | Fault::GroupLimit
            | Fault::InterruptAlreadyConnected
            | Fault::NoMoreInterrupts
            | Fault::UnknownInterrupt
            | Fault::InterruptIsSafe => 1,
        };
        assert_eq!(Fault::ALL.iter().map(|f| count(*f)).sum::<usize>(), 15);
    }
}
