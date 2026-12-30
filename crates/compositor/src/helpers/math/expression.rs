// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `Parser` is an own recursive-descent evaluator of the expression language muparser's default parser accepts (docs/MAP.md, section 7): numbers (decimal and hexadecimal), the constants `_pi` and `_e`, constants added with `DefineConst`, the binary operators `^` (right associative) `* / + - < > <= >= == != && ||` with muparser's precedence, one unary `+`/`-` per operand, the ternary `?:`, comma-separated expressions (the last one is the result) and the built-in functions sin cos tan asin acos atan sinh cosh tanh asinh acosh atanh log2 log10 log ln exp sqrt sign rint abs, atan2, rnd and the variadic sum avg min max. No muparser code is used; error texts follow muparser's messages.
// `rnd()` draws from an own xorshift generator.

use std::cell::Cell;
use std::collections::BTreeMap;

use crate::log;

/// A pair of expressions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExpressionVec2 {
    pub x: String,
    pub y: String,
}

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c' | '\x0b')
}

fn trim_expr_view(s: &str) -> &str {
    s.trim_matches(is_space)
}

impl ExpressionVec2 {
    /// `empty`.
    pub fn empty(&self) -> bool {
        self.x.is_empty() || self.y.is_empty()
    }
}

impl std::fmt::Display for ExpressionVec2 {
    /// Formats the value for display.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.empty() {
            return Ok(());
        }

        write!(f, "{} {}", self.x, self.y)
    }
}

/// Parses the expression vec2.
pub fn parse_expression_vec2(raw: &str) -> Result<ExpressionVec2, String> {
    let raw = trim_expr_view(raw);
    if raw.is_empty() {
        return Ok(ExpressionVec2::default());
    }

    let Some(space_pos) = raw.find(is_space) else {
        return Err("expression vec2 requires two expressions separated by whitespace".to_string());
    };

    let lhs = trim_expr_view(&raw[..space_pos]);
    let rhs = trim_expr_view(&raw[space_pos + 1..]);

    if lhs.is_empty() || rhs.is_empty() {
        return Err("expression vec2 requires two non-empty expressions".to_string());
    }

    Ok(ExpressionVec2 {
        x: lhs.to_string(),
        y: rhs.to_string(),
    })
}

/// A mathematical expression evaluator.
pub struct Expression {
    parser: Parser,
}

impl Default for Expression {
    fn default() -> Self {
        Self::new()
    }
}

impl Expression {
    /// Creates a new instance.
    pub fn new() -> Self {
        Self {
            parser: Parser::new(),
        }
    }

    /// Adds the variable.
    pub fn add_variable(&mut self, name: &str, val: f64) {
        self.parser.define_const(name, val);
    }

    /// `compute`.
    pub fn compute(&mut self, expr: &str) -> Option<f64> {
        self.parser.set_expr(expr);
        match self.parser.eval() {
            Ok(v) => return Some(v),
            Err(e) => log!(Err, "Expression::compute: mu threw: {}", e),
        }

        None
    }
}

// ---------------------------------------------------------------------------
// The evaluator (muparser's language, see the file header).
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Num(f64),
    Name(String),
    Op(&'static str),
    LParen,
    RParen,
    Comma,
    Question,
    Colon,
}

/// The expression parser: constants, the current expression, and the
/// random state of `rnd()`.
struct Parser {
    consts: BTreeMap<String, f64>,
    expr: String,
    rng: Cell<u64>,
}

const OPERATORS: [&str; 13] = [
    "&&", "||", "<=", ">=", "!=", "==", "<", ">", "+", "-", "*", "/", "^",
];

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Reads a number at the start of `s`
/// (decimal with optional fraction and exponent, or hexadecimal with an
/// optional binary exponent); `None` when the stream would fail, including
/// results out of range. Returns the value and the bytes consumed.
fn read_number(s: &str) -> Option<(f64, usize)> {
    let b = s.as_bytes();
    let mut i = 0;
    let value;

    if b.len() >= 2 && b[0] == b'0' && (b[1] == b'x' || b[1] == b'X') {
        i = 2;
        let mut mantissa = 0.0_f64;
        let mut digits = 0;
        while i < b.len() && (b[i] as char).is_ascii_hexdigit() {
            mantissa = mantissa * 16.0 + (b[i] as char).to_digit(16)? as f64;
            digits += 1;
            i += 1;
        }
        let mut scale = 1.0_f64;
        if i < b.len() && b[i] == b'.' {
            i += 1;
            while i < b.len() && (b[i] as char).is_ascii_hexdigit() {
                scale /= 16.0;
                mantissa += (b[i] as char).to_digit(16)? as f64 * scale;
                digits += 1;
                i += 1;
            }
        }
        if digits == 0 {
            return None;
        }
        let mut exp = 0_i32;
        if i < b.len() && (b[i] == b'p' || b[i] == b'P') {
            i += 1;
            let mut neg = false;
            if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
                neg = b[i] == b'-';
                i += 1;
            }
            let start = i;
            while i < b.len() && b[i].is_ascii_digit() {
                exp = exp.saturating_mul(10).saturating_add((b[i] - b'0') as i32);
                i += 1;
            }
            if i == start {
                return None;
            }
            if neg {
                exp = -exp;
            }
        }
        value = mantissa * 2.0_f64.powi(exp);
        if value.is_infinite() || (value == 0.0 && mantissa != 0.0) {
            return None;
        }
        return Some((value, i));
    }

    let start = i;
    let mut digits = 0;
    let mut nonzero = false;
    while i < b.len() && b[i].is_ascii_digit() {
        nonzero |= b[i] != b'0';
        digits += 1;
        i += 1;
    }
    if i < b.len() && b[i] == b'.' {
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            nonzero |= b[i] != b'0';
            digits += 1;
            i += 1;
        }
    }
    if digits == 0 {
        return None;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        let exp_start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == exp_start {
            return None;
        }
    }
    value = s[start..i].parse::<f64>().ok()?;
    // strtod reports ERANGE for overflow and for underflow to zero or a
    // subnormal; the stream then fails.
    if value.is_infinite() || (nonzero && value.abs() < f64::MIN_POSITIVE) {
        return None;
    }
    Some((value, i))
}

fn tokenize(expr: &str) -> Result<Vec<(Token, usize)>, String> {
    let mut tokens = Vec::new();
    let mut pos = 0;

    while pos < expr.len() {
        let rest = &expr[pos..];
        let c = rest.chars().next().unwrap_or(' ');

        if is_space(c) {
            pos += c.len_utf8();
            continue;
        }

        if c.is_ascii_digit() || c == '.' {
            if let Some((value, len)) = read_number(rest) {
                tokens.push((Token::Num(value), pos));
                pos += len;
                continue;
            }
            let len = rest
                .find(|ch: char| !is_name_char(ch) && ch != '.')
                .unwrap_or(rest.len())
                .max(1);
            return Err(format!(
                "Unexpected token \"{}\" found at position {}.",
                &rest[..len],
                pos
            ));
        }

        if is_name_char(c) {
            let len = rest
                .find(|ch: char| !is_name_char(ch))
                .unwrap_or(rest.len());
            tokens.push((Token::Name(rest[..len].to_string()), pos));
            pos += len;
            continue;
        }

        let simple = match c {
            '(' => Some(Token::LParen),
            ')' => Some(Token::RParen),
            ',' => Some(Token::Comma),
            '?' => Some(Token::Question),
            ':' => Some(Token::Colon),
            _ => None,
        };
        if let Some(t) = simple {
            tokens.push((t, pos));
            pos += 1;
            continue;
        }

        if let Some(op) = OPERATORS.iter().find(|op| rest.starts_with(**op)) {
            tokens.push((Token::Op(op), pos));
            pos += op.len();
            continue;
        }

        return Err(format!(
            "Unexpected token \"{}\" found at position {}.",
            rest.trim_end_matches(is_space),
            pos
        ));
    }

    Ok(tokens)
}

/// Built-in functions: (name, minimum arguments, maximum arguments).
const FUNCTIONS: [(&str, usize, usize); 27] = [
    ("sin", 1, 1),
    ("cos", 1, 1),
    ("tan", 1, 1),
    ("asin", 1, 1),
    ("acos", 1, 1),
    ("atan", 1, 1),
    ("sinh", 1, 1),
    ("cosh", 1, 1),
    ("tanh", 1, 1),
    ("asinh", 1, 1),
    ("acosh", 1, 1),
    ("atanh", 1, 1),
    ("log2", 1, 1),
    ("log10", 1, 1),
    ("log", 1, 1),
    ("ln", 1, 1),
    ("exp", 1, 1),
    ("sqrt", 1, 1),
    ("sign", 1, 1),
    ("rint", 1, 1),
    ("abs", 1, 1),
    ("atan2", 2, 2),
    ("rnd", 0, 0),
    ("sum", 1, usize::MAX),
    ("avg", 1, usize::MAX),
    ("min", 1, usize::MAX),
    ("max", 1, usize::MAX),
];

struct Eval<'a> {
    tokens: &'a [(Token, usize)],
    pos: usize,
    end: usize,
    parser: &'a Parser,
}

fn truth(v: f64) -> bool {
    v != 0.0
}

fn from_bool(b: bool) -> f64 {
    if b { 1.0 } else { 0.0 }
}

impl Eval<'_> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos).map(|(t, _)| t)
    }

    fn position(&self) -> usize {
        self.tokens
            .get(self.pos)
            .map(|(_, p)| *p)
            .unwrap_or(self.end)
    }

    fn unexpected(&self) -> String {
        match self.tokens.get(self.pos) {
            None => format!("Unexpected end of expression at position {}", self.end),
            Some((Token::Num(_), p)) | Some((Token::Name(_), p)) => {
                format!("Unexpected value found at position {p}")
            }
            Some((Token::Op(op), p)) => {
                format!("Unexpected operator \"{op}\" found at position {p}")
            }
            Some((Token::LParen, p)) => format!("Unexpected parenthesis \"(\" at position {p}"),
            Some((Token::RParen, p)) => format!("Unexpected parenthesis \")\" at position {p}"),
            Some((Token::Comma, p)) => format!("Unexpected \",\" at position {p}"),
            Some((Token::Question, p)) | Some((Token::Colon, p)) => {
                format!("Unexpected conditional at position {p}")
            }
        }
    }

    /// The whole expression: comma-separated results, the last one counts.
    fn top(&mut self) -> Result<f64, String> {
        let mut v = self.ternary()?;
        while self.peek() == Some(&Token::Comma) {
            self.pos += 1;
            v = self.ternary()?;
        }
        if self.pos < self.tokens.len() {
            return Err(self.unexpected());
        }
        Ok(v)
    }

    fn ternary(&mut self) -> Result<f64, String> {
        let cond = self.binary(0)?;
        if self.peek() != Some(&Token::Question) {
            return Ok(cond);
        }
        self.pos += 1;
        let a = self.ternary()?;
        if self.peek() != Some(&Token::Colon) {
            return Err("If-then-else operator is missing an else clause".to_string());
        }
        self.pos += 1;
        let b = self.ternary()?;
        Ok(if truth(cond) { a } else { b })
    }

    /// Binary operators by precedence level: 0 `||`, 1 `&&`, 2 comparisons,
    /// 3 `+ -`, 4 `* /` (muparser's prLOR, prLAND, prCMP, prADD_SUB,
    /// prMUL_DIV); all left associative.
    fn binary(&mut self, level: u8) -> Result<f64, String> {
        const LEVELS: [&[&str]; 5] = [
            &["||"],
            &["&&"],
            &["<=", ">=", "!=", "==", "<", ">"],
            &["+", "-"],
            &["*", "/"],
        ];
        if level as usize >= LEVELS.len() {
            return self.unary();
        }
        let mut lhs = self.binary(level + 1)?;
        while let Some(Token::Op(op)) = self.peek() {
            let op = *op;
            if !LEVELS[level as usize].contains(&op) {
                break;
            }
            self.pos += 1;
            let rhs = self.binary(level + 1)?;
            lhs = match op {
                "||" => from_bool(truth(lhs) || truth(rhs)),
                "&&" => from_bool(truth(lhs) && truth(rhs)),
                "<=" => from_bool(lhs <= rhs),
                ">=" => from_bool(lhs >= rhs),
                "!=" => from_bool(lhs != rhs),
                "==" => from_bool(lhs == rhs),
                "<" => from_bool(lhs < rhs),
                ">" => from_bool(lhs > rhs),
                "+" => lhs + rhs,
                "-" => lhs - rhs,
                "*" => lhs * rhs,
                _ => lhs / rhs,
            };
        }
        Ok(lhs)
    }

    /// One optional sign, then a power.
    fn unary(&mut self) -> Result<f64, String> {
        match self.peek() {
            Some(Token::Op("-")) => {
                self.pos += 1;
                Ok(-self.power()?)
            }
            Some(Token::Op("+")) => {
                self.pos += 1;
                self.power()
            }
            _ => self.power(),
        }
    }

    /// `^`, right associative; the exponent may carry a sign.
    fn power(&mut self) -> Result<f64, String> {
        let base = self.primary()?;
        if self.peek() == Some(&Token::Op("^")) {
            self.pos += 1;
            let exp = self.unary()?;
            return Ok(base.powf(exp));
        }
        Ok(base)
    }

    fn primary(&mut self) -> Result<f64, String> {
        let Some((token, at)) = self.tokens.get(self.pos).cloned() else {
            return Err(self.unexpected());
        };
        match token {
            Token::Num(v) => {
                self.pos += 1;
                Ok(v)
            }
            Token::LParen => {
                self.pos += 1;
                let v = self.ternary()?;
                match self.peek() {
                    Some(Token::RParen) => {
                        self.pos += 1;
                        Ok(v)
                    }
                    Some(Token::Comma) => Err(format!(
                        "Function arguments used without a function (position: {})",
                        self.position()
                    )),
                    None => Err("Missing parenthesis".to_string()),
                    _ => Err(self.unexpected()),
                }
            }
            Token::Name(name) => {
                let is_call = matches!(self.tokens.get(self.pos + 1), Some((Token::LParen, _)));
                if is_call {
                    if let Some((_, min, max)) = FUNCTIONS.iter().find(|(n, _, _)| *n == name) {
                        self.pos += 2;
                        return self.call(&name, *min, *max);
                    }
                } else if let Some(v) = self.parser.lookup_const(&name) {
                    self.pos += 1;
                    return Ok(v);
                }
                Err(format!(
                    "Unexpected token \"{name}\" found at position {at}."
                ))
            }
            _ => Err(self.unexpected()),
        }
    }

    /// The arguments of a call after its `(`, and the call.
    fn call(&mut self, name: &str, min: usize, max: usize) -> Result<f64, String> {
        let mut args = Vec::new();
        if self.peek() != Some(&Token::RParen) {
            loop {
                args.push(self.ternary()?);
                if self.peek() == Some(&Token::Comma) {
                    self.pos += 1;
                    continue;
                }
                break;
            }
        }
        match self.peek() {
            Some(Token::RParen) => self.pos += 1,
            None => return Err("Missing parenthesis".to_string()),
            _ => return Err(self.unexpected()),
        }
        let at = self.position();
        if args.len() < min {
            return Err(format!(
                "Too few parameters for function \"{name}\" at expression position {at}"
            ));
        }
        if args.len() > max {
            return Err(format!(
                "Too many parameters for function \"{name}\" at expression position {at}"
            ));
        }

        let a = args.first().copied().unwrap_or(0.0);
        Ok(match name {
            "sin" => a.sin(),
            "cos" => a.cos(),
            "tan" => a.tan(),
            "asin" => a.asin(),
            "acos" => a.acos(),
            "atan" => a.atan(),
            "sinh" => a.sinh(),
            "cosh" => a.cosh(),
            "tanh" => a.tanh(),
            "asinh" => a.asinh(),
            "acosh" => a.acosh(),
            "atanh" => a.atanh(),
            "log2" => a.log2(),
            "log10" => a.log10(),
            "log" | "ln" => a.ln(),
            "exp" => a.exp(),
            "sqrt" => a.sqrt(),
            "sign" => {
                if a < 0.0 {
                    -1.0
                } else if a > 0.0 {
                    1.0
                } else {
                    0.0
                }
            }
            "rint" => (a + 0.5).floor(),
            "abs" => {
                if a >= 0.0 {
                    a
                } else {
                    -a
                }
            }
            "atan2" => a.atan2(args[1]),
            "rnd" => self.parser.rnd(),
            "sum" => args.iter().sum(),
            "avg" => args.iter().sum::<f64>() / args.len() as f64,
            "min" => args
                .iter()
                .copied()
                .fold(f64::INFINITY, |m, v| if v < m { v } else { m }),
            _ => args
                .iter()
                .copied()
                .fold(f64::NEG_INFINITY, |m, v| if v > m { v } else { m }),
        })
    }
}

impl Parser {
    fn new() -> Self {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9e37_79b9_7f4a_7c15)
            | 1;
        Self {
            consts: BTreeMap::new(),
            expr: String::new(),
            rng: Cell::new(seed),
        }
    }

    fn define_const(&mut self, name: &str, val: f64) {
        self.consts.insert(name.to_string(), val);
    }

    fn lookup_const(&self, name: &str) -> Option<f64> {
        match name {
            // muparser 2.3's `_pi` is this truncated value, not `f64::consts::PI`.
            #[allow(clippy::approx_constant)]
            "_pi" => Some(3.141592653589),
            "_e" => Some(std::f64::consts::E),
            _ => self.consts.get(name).copied(),
        }
    }

    fn rnd(&self) -> f64 {
        let mut x = self.rng.get();
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng.set(x);
        (x >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Sets the expr.
    fn set_expr(&mut self, expr: &str) {
        self.expr = expr.to_string();
    }

    /// `Eval`.
    fn eval(&self) -> Result<f64, String> {
        if self.expr.trim_matches(is_space).is_empty() {
            return Err("Expression is empty.".to_string());
        }
        let tokens = tokenize(&self.expr)?;
        let mut e = Eval {
            tokens: &tokens,
            pos: 0,
            end: self.expr.len(),
            parser: self,
        };
        e.top()
    }
}
