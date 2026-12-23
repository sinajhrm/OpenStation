//! Arithmetic in number fields: what a user types into any field that
//! takes a number (`100+25`, `(400-12)/2`, `3*45`, `-2^3`, `sqrt(2)*50`,
//! `90°`) becomes its value.
//!
//! Grammar (usual precedence; `^` binds right and tighter than a sign, so
//! `-2^2` is −4):
//!
//! ```text
//! expr    = term (("+" | "-") term)*
//! term    = signed (("*" | "/" | "%") signed)*
//! signed  = ("+" | "-") signed | power
//! power   = primary ("^" signed)?
//! primary = number | "(" expr ")" | name | name "(" expr ("," expr)* ")"
//! ```
//!
//! Names: `pi`, `e`. Functions: `sqrt`, `abs`, `round`, `floor`, `ceil`,
//! `min`, `max`, `hypot`, and trigonometry in **degrees** (the unit of
//! every angle field): `sin`, `cos`, `tan`, `asin`, `acos`, `atan`,
//! `atan2(y, x)`. A unit after a number is accepted and ignored (`mm`,
//! `deg`, `°`): the field's unit is the one it shows. Nothing that is
//! not finite comes out (`1/0` is no number).

/// The value of `text`, or `None` when it is not a well-formed
/// expression or its value is not finite.
#[must_use]
pub fn eval(text: &str) -> Option<f64> {
    let tokens = lex(text)?;
    if tokens.is_empty() {
        return None;
    }
    let mut p = Parser { tokens, at: 0 };
    let v = p.expr(0)?;
    (p.at == p.tokens.len() && v.is_finite()).then_some(v)
}

/// [`eval`] for a field that holds a whole number: the value rounded
/// to the nearest integer.
#[must_use]
pub fn eval_int(text: &str) -> Option<i64> {
    let v = eval(text)?.round();
    // In range of i64 (the fields' ranges are far smaller).
    #[allow(clippy::cast_possible_truncation)]
    (v.abs() < 9.0e15).then_some(v as i64)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Tok {
    Num(f64),
    Name(usize, usize),
    Op(char),
    Open,
    Close,
    Comma,
}

fn lex(text: &str) -> Option<Vec<Tok>> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
        } else if c.is_ascii_digit() || c == '.' {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            // An exponent: 1e3, 2.5E-2 (an `e` not followed by a digit or a
            // sign and digit is the constant e, which is no use right
            // after a number and so is an error below).
            if i < chars.len() && (chars[i] == 'e' || chars[i] == 'E') {
                let mut j = i + 1;
                if j < chars.len() && (chars[j] == '+' || chars[j] == '-') {
                    j += 1;
                }
                if j < chars.len() && chars[j].is_ascii_digit() {
                    while j < chars.len() && chars[j].is_ascii_digit() {
                        j += 1;
                    }
                    i = j;
                }
            }
            let s: String = chars[start..i].iter().collect();
            out.push(Tok::Num(s.parse::<f64>().ok()?));
            // A unit after a number (spaces between allowed): ignored.
            let mut j = i;
            while chars.get(j).is_some_and(|c| c.is_whitespace()) {
                j += 1;
            }
            if chars.get(j) == Some(&'°') {
                i = j + 1;
            } else {
                for unit in ["mm", "deg"] {
                    let n = unit.len();
                    if j + n <= chars.len()
                        && chars[j..j + n]
                            .iter()
                            .collect::<String>()
                            .eq_ignore_ascii_case(unit)
                        && !chars.get(j + n).is_some_and(|c| c.is_alphanumeric())
                    {
                        i = j + n;
                        break;
                    }
                }
            }
        } else if c.is_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            out.push(Tok::Name(start, i));
        } else {
            out.push(match c {
                '+' | '-' | '*' | '/' | '%' | '^' => Tok::Op(c),
                '×' => Tok::Op('*'),
                '÷' => Tok::Op('/'),
                '−' => Tok::Op('-'),
                '(' => Tok::Open,
                ')' => Tok::Close,
                ',' | ';' => Tok::Comma,
                _ => return None,
            });
            i += 1;
        }
    }
    // Names are resolved by their text: keep it alongside.
    Some(
        out.into_iter()
            .map(|t| match t {
                Tok::Name(a, b) => {
                    let name: String = chars[a..b].iter().collect::<String>().to_ascii_lowercase();
                    Tok::Name(name_id(&name), 0)
                }
                other => other,
            })
            .collect(),
    )
}

/// The names the evaluator knows, by index (`usize::MAX`: unknown).
const NAMES: [&str; 18] = [
    "pi", "e", "sqrt", "abs", "round", "floor", "ceil", "min", "max", "hypot", "sin", "cos", "tan",
    "asin", "acos", "atan", "atan2", "exp",
];

fn name_id(name: &str) -> usize {
    NAMES.iter().position(|n| *n == name).unwrap_or(usize::MAX)
}

struct Parser {
    tokens: Vec<Tok>,
    at: usize,
}

/// Deeper nesting than this is refused (a pathological paste cannot run
/// the stack out).
const MAX_DEPTH: usize = 64;

impl Parser {
    fn peek(&self) -> Option<Tok> {
        self.tokens.get(self.at).copied()
    }

    fn eat(&mut self, t: Tok) -> bool {
        if self.peek() == Some(t) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn expr(&mut self, depth: usize) -> Option<f64> {
        if depth > MAX_DEPTH {
            return None;
        }
        let mut v = self.term(depth)?;
        loop {
            if self.eat(Tok::Op('+')) {
                v += self.term(depth)?;
            } else if self.eat(Tok::Op('-')) {
                v -= self.term(depth)?;
            } else {
                return Some(v);
            }
        }
    }

    fn term(&mut self, depth: usize) -> Option<f64> {
        let mut v = self.signed(depth)?;
        loop {
            if self.eat(Tok::Op('*')) {
                v *= self.signed(depth)?;
            } else if self.eat(Tok::Op('/')) {
                v /= self.signed(depth)?;
            } else if self.eat(Tok::Op('%')) {
                v %= self.signed(depth)?;
            } else {
                return Some(v);
            }
        }
    }

    fn signed(&mut self, depth: usize) -> Option<f64> {
        if depth > MAX_DEPTH {
            return None;
        }
        if self.eat(Tok::Op('-')) {
            return Some(-self.signed(depth + 1)?);
        }
        if self.eat(Tok::Op('+')) {
            return self.signed(depth + 1);
        }
        self.power(depth)
    }

    fn power(&mut self, depth: usize) -> Option<f64> {
        let base = self.primary(depth)?;
        if self.eat(Tok::Op('^')) {
            let exp = self.signed(depth + 1)?;
            return Some(base.powf(exp));
        }
        Some(base)
    }

    fn primary(&mut self, depth: usize) -> Option<f64> {
        match self.peek()? {
            Tok::Num(v) => {
                self.at += 1;
                Some(v)
            }
            Tok::Open => {
                self.at += 1;
                let v = self.expr(depth + 1)?;
                self.eat(Tok::Close).then_some(v)
            }
            Tok::Name(id, _) => {
                self.at += 1;
                let name = *NAMES.get(id)?;
                match name {
                    "pi" => return Some(std::f64::consts::PI),
                    "e" => return Some(std::f64::consts::E),
                    _ => {}
                }
                if !self.eat(Tok::Open) {
                    return None;
                }
                let mut args = vec![self.expr(depth + 1)?];
                while self.eat(Tok::Comma) {
                    args.push(self.expr(depth + 1)?);
                }
                if !self.eat(Tok::Close) {
                    return None;
                }
                call(name, &args)
            }
            _ => None,
        }
    }
}

fn call(name: &str, a: &[f64]) -> Option<f64> {
    let one = |f: fn(f64) -> f64| (a.len() == 1).then(|| f(a[0]));
    let two = |f: fn(f64, f64) -> f64| (a.len() == 2).then(|| f(a[0], a[1]));
    match name {
        "sqrt" => one(f64::sqrt),
        "abs" => one(f64::abs),
        "round" => one(f64::round),
        "floor" => one(f64::floor),
        "ceil" => one(f64::ceil),
        "exp" => one(f64::exp),
        "sin" => one(|x| x.to_radians().sin()),
        "cos" => one(|x| x.to_radians().cos()),
        "tan" => one(|x| x.to_radians().tan()),
        "asin" => one(|x| x.asin().to_degrees()),
        "acos" => one(|x| x.acos().to_degrees()),
        "atan" => one(|x| x.atan().to_degrees()),
        "atan2" => two(|y, x| y.atan2(x).to_degrees()),
        "hypot" => two(f64::hypot),
        "min" => (!a.is_empty()).then(|| a.iter().copied().fold(f64::INFINITY, f64::min)),
        "max" => (!a.is_empty()).then(|| a.iter().copied().fold(f64::NEG_INFINITY, f64::max)),
        _ => None,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    fn close(text: &str, want: f64) {
        let got = eval(text).unwrap_or_else(|| panic!("{text} gave no value"));
        assert!((got - want).abs() < 1e-9, "{text} = {got}, want {want}");
    }

    #[test]
    fn plain_numbers_and_the_four_operations_with_precedence() {
        close("42", 42.0);
        close("  -12.5 ", -12.5);
        close(".5", 0.5);
        close("1e3", 1000.0);
        close("2.5E-2", 0.025);
        close("100+25", 125.0);
        close("400-12/2", 394.0);
        close("(400-12)/2", 194.0);
        close("3*45", 135.0);
        close("10 % 4", 2.0);
        close("2*-3", -6.0);
        close("--4", 4.0);
        close("2^3^2", 512.0);
        close("-2^2", -4.0);
        close("2^-1", 0.5);
        close("1 + 2 * 3 - 4 / 2", 5.0);
    }

    #[test]
    fn units_names_and_functions() {
        close("90°", 90.0);
        close("90 deg", 90.0);
        close("25mm+5mm", 30.0);
        close("pi", std::f64::consts::PI);
        close("sqrt(2)*50", 2f64.sqrt() * 50.0);
        close("cos(60)", 0.5);
        close("atan2(1, 1)", 45.0);
        close("max(3, 9, 4) - min(2, 5)", 7.0);
        close("hypot(3,4)", 5.0);
        close("round(2.6)+floor(2.6)+ceil(2.1)", 8.0);
        close("ABS(-3)", 3.0);
        close("3×4÷2−1", 5.0);
        assert_eq!(eval_int("10/4"), Some(3));
        assert_eq!(eval_int("7*3"), Some(21));
    }

    #[test]
    fn what_is_not_a_number_gives_none() {
        for bad in [
            "", "   ", "1/0", "abc", "2 +", "(1+2", "1+2)", "sqrt(-1)", "foo(2)", "sin", "1 2",
            "min()", "atan2(1)", "1..2", "#", "e3",
        ] {
            assert_eq!(eval(bad), None, "{bad:?} should not be a number");
        }
        // A pathological nesting is refused, not a stack overflow.
        let deep = format!("{}1{}", "(".repeat(5000), ")".repeat(5000));
        assert_eq!(eval(&deep), None);
        let signs = format!("{}1", "-".repeat(5000));
        assert_eq!(eval(&signs), None);
    }

    /// Every number field of the interface takes arithmetic: they are all
    /// made by `ui::kit::{num, slider}`, none directly.
    #[test]
    fn every_number_field_of_the_interface_takes_arithmetic() {
        fn scan(dir: &std::path::Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    scan(&path, found);
                } else if path.extension().is_some_and(|e| e == "rs")
                    && path.file_name().is_some_and(|n| n != "kit.rs")
                {
                    let text = std::fs::read_to_string(&path).unwrap();
                    for (i, line) in text.lines().enumerate() {
                        if line.contains("DragValue::new(") || line.contains("Slider::new(") {
                            found.push(format!("{}:{}", path.display(), i + 1));
                        }
                    }
                }
            }
        }
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        scan(&src.join("ui"), &mut found);
        let ui_rs = std::fs::read_to_string(src.join("ui.rs")).unwrap();
        for (i, line) in ui_rs.lines().enumerate() {
            if line.contains("DragValue::new(") || line.contains("Slider::new(") {
                found.push(format!("ui.rs:{}", i + 1));
            }
        }
        assert!(
            found.is_empty(),
            "number fields without arithmetic: {found:#?}"
        );
    }
}
