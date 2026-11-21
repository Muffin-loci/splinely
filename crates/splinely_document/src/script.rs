//! Splinely behavior scripts: a small, total, capability-limited language that
//! runs the same way in Rust (native runtime, viewer, editor Bevy system) and in
//! the browser runtime (`runtime/src/splinely.js` has a twin interpreter).
//!
//! It is the constrained path for "Bevy systems → browser code" and the safe
//! alternative to native `customJs`: scripts cannot loop, allocate unbounded
//! memory, reach the network or the filesystem, or call anything but the
//! runtime capabilities below. Every run has a step budget.
//!
//! ```text
//! on start { set speed = 0; }
//! on frame when speed < 1 { set speed = min(1, speed + dt * 0.5); }
//! on click(button) { play wave; fade walk to 0 over 0.3; emit "greet"; }
//! on "clip.end"(wave) { prop hand.rotation = 0; sound hello; }
//! ```
//!
//! Statements produce ordinary [`Action`]s, which the host applies exactly as
//! state-machine actions (and validates the same way).
use crate::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A named script stored in the project.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Behavior {
    pub id: String,
    pub source: String,
}

/// Steps (expression nodes + statements) one rule run may take.
pub const SCRIPT_STEPS_PER_RUN: u32 = 10_000;
/// Steps all scripts together may take per frame/event before the host stops them.
pub const SCRIPT_STEPS_PER_FRAME: u32 = 100_000;
/// Parsed nodes (expressions + statements) per script.
pub const SCRIPT_MAX_NODES: usize = 10_000;
/// Syntax-tree depth: parentheses, blocks, unary and binary operator chains all
/// count, so evaluating a script never recurses deeper than this.
pub const SCRIPT_MAX_DEPTH: usize = 128;
/// Actions one run may emit.
pub const SCRIPT_MAX_ACTIONS: usize = 1_000;
/// Longest string literal.
pub const SCRIPT_MAX_STRING: usize = 256;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Number(f64),
    Bool(bool),
    Str(String),
}
impl Value {
    fn from_json(v: &serde_json::Value) -> Option<Value> {
        match v {
            serde_json::Value::Number(n) => n.as_f64().map(Value::Number),
            serde_json::Value::Bool(b) => Some(Value::Bool(*b)),
            serde_json::Value::String(s) if s.len() <= SCRIPT_MAX_STRING => {
                Some(Value::Str(s.clone()))
            }
            _ => None,
        }
    }
    fn to_json(&self) -> serde_json::Value {
        match self {
            Value::Number(n) => serde_json::Number::from_f64(*n)
                .map(serde_json::Value::Number)
                .unwrap_or(serde_json::Value::Null),
            Value::Bool(b) => serde_json::Value::Bool(*b),
            Value::Str(s) => serde_json::Value::String(s.clone()),
        }
    }
    fn truthy(&self) -> bool {
        match self {
            Value::Number(n) => *n != 0.0,
            Value::Bool(b) => *b,
            Value::Str(s) => !s.is_empty(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Trigger {
    Start,
    Frame,
    Event {
        name: String,
        target: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Num(f64),
    Bool(bool),
    Str(String),
    /// Project variable or builtin (`dt`, `time`, `pointerX`, `pointerY`).
    Name(String),
    Unary(char, Box<Expr>),
    Binary(&'static str, Box<Expr>, Box<Expr>),
    Call(String, Vec<Expr>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Stmt {
    Set(String, Expr),
    Play(String),
    Stop(String),
    Fade(String, Expr, Expr),
    Emit(String, Option<String>),
    Prop(String, Property, Expr),
    Sound(String),
    If(Expr, Vec<Stmt>, Vec<Stmt>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub trigger: Trigger,
    pub when: Option<Expr>,
    pub body: Vec<Stmt>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    pub rules: Vec<Rule>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptError {
    pub line: usize,
    pub message: String,
}
impl std::fmt::Display for ScriptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

// ------------------------------------------------------------------ lexer

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Num(f64),
    Str(String),
    Ident(String),
    Sym(&'static str),
}

const SYMBOLS: [&str; 22] = [
    "==", "!=", "<=", ">=", "&&", "||", "(", ")", "{", "}", ";", ",", ".", "=", "<", ">", "+", "-",
    "*", "/", "%", "!",
];

fn lex(source: &str) -> Result<Vec<(Tok, usize)>, ScriptError> {
    let bytes = source.as_bytes();
    let mut out = Vec::new();
    let (mut i, mut line) = (0, 1);
    let fail = |line, message: &str| ScriptError {
        line,
        message: message.into(),
    };
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\n' {
            line += 1;
            i += 1;
        } else if b.is_ascii_whitespace() {
            i += 1;
        } else if b == b'#' || (b == b'/' && bytes.get(i + 1) == Some(&b'/')) {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if b.is_ascii_digit() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            let n: f64 = source[start..i]
                .parse()
                .map_err(|_| fail(line, "invalid number"))?;
            if !n.is_finite() {
                return Err(fail(line, "invalid number"));
            }
            out.push((Tok::Num(n), line));
        } else if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'-'))
            {
                i += 1;
            }
            out.push((Tok::Ident(source[start..i].to_string()), line));
        } else if b == b'"' {
            let start = i + 1;
            i += 1;
            while i < bytes.len() && bytes[i] != b'"' {
                if bytes[i] == b'\n' || bytes[i] == b'\\' {
                    return Err(fail(line, "strings cannot contain line breaks or escapes"));
                }
                i += 1;
            }
            if i >= bytes.len() {
                return Err(fail(line, "unterminated string"));
            }
            let text = &source[start..i];
            if text.len() > SCRIPT_MAX_STRING {
                return Err(fail(line, "string longer than 256 bytes"));
            }
            out.push((Tok::Str(text.to_string()), line));
            i += 1;
        } else {
            let sym = SYMBOLS
                .iter()
                .find(|s| source[i..].starts_with(**s))
                .ok_or_else(|| fail(line, &format!("unexpected character {:?}", b as char)))?;
            out.push((Tok::Sym(sym), line));
            i += sym.len();
        }
    }
    Ok(out)
}

// ----------------------------------------------------------------- parser

struct Parser {
    toks: Vec<(Tok, usize)>,
    pos: usize,
    nodes: usize,
    depth: usize,
}

const KEYWORDS: [&str; 16] = [
    "on", "when", "set", "play", "stop", "fade", "to", "over", "emit", "prop", "sound", "if",
    "else", "true", "false", "start",
];

impl Parser {
    fn line(&self) -> usize {
        self.toks
            .get(self.pos)
            .or(self.toks.last())
            .map_or(1, |t| t.1)
    }
    fn fail<T>(&self, message: impl Into<String>) -> Result<T, ScriptError> {
        Err(ScriptError {
            line: self.line(),
            message: message.into(),
        })
    }
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos).map(|t| &t.0)
    }
    fn is_sym(&self, s: &str) -> bool {
        matches!(self.peek(), Some(Tok::Sym(x)) if *x == s)
    }
    fn is_word(&self, w: &str) -> bool {
        matches!(self.peek(), Some(Tok::Ident(x)) if x == w)
    }
    fn expect_sym(&mut self, s: &str) -> Result<(), ScriptError> {
        if self.is_sym(s) {
            self.pos += 1;
            Ok(())
        } else {
            self.fail(format!("expected '{s}'"))
        }
    }
    fn expect_word(&mut self, w: &str) -> Result<(), ScriptError> {
        if self.is_word(w) {
            self.pos += 1;
            Ok(())
        } else {
            self.fail(format!("expected '{w}'"))
        }
    }
    fn count(&mut self) -> Result<(), ScriptError> {
        self.nodes += 1;
        if self.nodes > SCRIPT_MAX_NODES {
            return self.fail("script too large (10000 nodes)");
        }
        Ok(())
    }
    fn enter(&mut self) -> Result<(), ScriptError> {
        self.depth += 1;
        if self.depth > SCRIPT_MAX_DEPTH {
            return self.fail("script nested deeper than 128");
        }
        Ok(())
    }
    /// An ID (document IDs: letters, digits, `_ - .`). Dots join identifiers.
    fn id(&mut self) -> Result<String, ScriptError> {
        let mut out = match self.peek() {
            Some(Tok::Ident(x)) => x.clone(),
            Some(Tok::Str(x)) => {
                let x = x.clone();
                self.pos += 1;
                return Ok(x);
            }
            _ => return self.fail("expected a name"),
        };
        self.pos += 1;
        while self.is_sym(".") && matches!(self.toks.get(self.pos + 1), Some((Tok::Ident(_), _))) {
            if let Some((Tok::Ident(x), _)) = self.toks.get(self.pos + 1) {
                out.push('.');
                out.push_str(x);
            }
            self.pos += 2;
        }
        Ok(out)
    }
    fn program(&mut self) -> Result<Program, ScriptError> {
        let mut rules = vec![];
        while self.peek().is_some() {
            rules.push(self.rule()?);
        }
        Ok(Program { rules })
    }
    fn rule(&mut self) -> Result<Rule, ScriptError> {
        self.expect_word("on")?;
        let trigger = if self.is_word("start") {
            self.pos += 1;
            Trigger::Start
        } else if self.is_word("frame") {
            self.pos += 1;
            Trigger::Frame
        } else {
            let name = self.id()?;
            let target = if self.is_sym("(") {
                self.pos += 1;
                let t = self.id()?;
                self.expect_sym(")")?;
                Some(t)
            } else {
                None
            };
            Trigger::Event { name, target }
        };
        let when = if self.is_word("when") {
            self.pos += 1;
            Some(self.expr()?)
        } else {
            None
        };
        let body = self.block()?;
        Ok(Rule {
            trigger,
            when,
            body,
        })
    }
    fn block(&mut self) -> Result<Vec<Stmt>, ScriptError> {
        self.enter()?;
        self.expect_sym("{")?;
        let mut out = vec![];
        while !self.is_sym("}") {
            if self.peek().is_none() {
                return self.fail("missing '}'");
            }
            out.push(self.stmt()?);
        }
        self.pos += 1;
        self.depth -= 1;
        Ok(out)
    }
    fn stmt(&mut self) -> Result<Stmt, ScriptError> {
        self.count()?;
        let word = match self.peek() {
            Some(Tok::Ident(w)) => w.clone(),
            _ => return self.fail("expected a statement"),
        };
        self.pos += 1;
        let stmt = match word.as_str() {
            "set" => {
                let name = self.id()?;
                self.expect_sym("=")?;
                Stmt::Set(name, self.expr()?)
            }
            "play" => Stmt::Play(self.id()?),
            "stop" => Stmt::Stop(self.id()?),
            "fade" => {
                let clip = self.id()?;
                self.expect_word("to")?;
                let weight = self.expr()?;
                let over = if self.is_word("over") {
                    self.pos += 1;
                    self.expr()?
                } else {
                    Expr::Num(0.0)
                };
                Stmt::Fade(clip, weight, over)
            }
            "emit" => {
                let name = self.id()?;
                let target = if self.is_sym("(") {
                    self.pos += 1;
                    let t = self.id()?;
                    self.expect_sym(")")?;
                    Some(t)
                } else {
                    None
                };
                Stmt::Emit(name, target)
            }
            "prop" => {
                let path = self.id()?;
                let (node, property) = path.rsplit_once('.').ok_or_else(|| ScriptError {
                    line: self.line(),
                    message: "prop needs node.property".into(),
                })?;
                let property = numeric_property(property).ok_or_else(|| ScriptError {
                    line: self.line(),
                    message: format!("prop: {property} is not a numeric property"),
                })?;
                let node = node.to_string();
                self.expect_sym("=")?;
                Stmt::Prop(node, property, self.expr()?)
            }
            "sound" => Stmt::Sound(self.id()?),
            "if" => {
                let cond = self.expr()?;
                let then = self.block()?;
                let otherwise = if self.is_word("else") {
                    self.pos += 1;
                    if self.is_word("if") {
                        self.enter()?;
                        let nested = self.stmt()?;
                        self.depth -= 1;
                        vec![nested]
                    } else {
                        self.block()?
                    }
                } else {
                    vec![]
                };
                return Ok(Stmt::If(cond, then, otherwise));
            }
            other => return self.fail(format!("unknown statement {other}")),
        };
        self.expect_sym(";")?;
        Ok(stmt)
    }
    fn expr(&mut self) -> Result<Expr, ScriptError> {
        self.binary(0)
    }
    fn binary(&mut self, level: usize) -> Result<Expr, ScriptError> {
        const LEVELS: [&[&str]; 5] = [
            &["||"],
            &["&&"],
            &["==", "!=", "<", "<=", ">", ">="],
            &["+", "-"],
            &["*", "/", "%"],
        ];
        if level == LEVELS.len() {
            return self.unary();
        }
        let mut left = self.binary(level + 1)?;
        let depth = self.depth;
        loop {
            let op = match self.peek() {
                Some(Tok::Sym(s)) if LEVELS[level].contains(s) => *s,
                _ => break,
            };
            self.pos += 1;
            self.count()?;
            // A left-deep chain nests one level per operator.
            self.enter()?;
            let right = self.binary(level + 1)?;
            left = Expr::Binary(op, Box::new(left), Box::new(right));
        }
        self.depth = depth;
        Ok(left)
    }
    fn unary(&mut self) -> Result<Expr, ScriptError> {
        self.count()?;
        if self.is_sym("-") || self.is_sym("!") {
            let op = if self.is_sym("-") { '-' } else { '!' };
            self.pos += 1;
            self.enter()?;
            let inner = self.unary()?;
            self.depth -= 1;
            return Ok(Expr::Unary(op, Box::new(inner)));
        }
        match self.peek().cloned() {
            Some(Tok::Num(n)) => {
                self.pos += 1;
                Ok(Expr::Num(n))
            }
            Some(Tok::Str(s)) => {
                self.pos += 1;
                Ok(Expr::Str(s))
            }
            Some(Tok::Sym("(")) => {
                self.pos += 1;
                self.enter()?;
                let e = self.expr()?;
                self.depth -= 1;
                self.expect_sym(")")?;
                Ok(e)
            }
            Some(Tok::Ident(name)) => {
                self.pos += 1;
                match name.as_str() {
                    "true" => return Ok(Expr::Bool(true)),
                    "false" => return Ok(Expr::Bool(false)),
                    _ => {}
                }
                if KEYWORDS.contains(&name.as_str()) {
                    return self.fail(format!("{name} is a keyword"));
                }
                if self.is_sym("(") {
                    self.pos += 1;
                    self.enter()?;
                    let mut args = vec![];
                    if !self.is_sym(")") {
                        loop {
                            args.push(self.expr()?);
                            if self.is_sym(",") {
                                self.pos += 1;
                            } else {
                                break;
                            }
                        }
                    }
                    self.depth -= 1;
                    self.expect_sym(")")?;
                    let arity = function_arity(&name).ok_or_else(|| ScriptError {
                        line: self.line(),
                        message: format!("unknown function {name}"),
                    })?;
                    if !arity.contains(&args.len()) {
                        return self.fail(format!("{name} takes {arity:?} arguments"));
                    }
                    return Ok(Expr::Call(name, args));
                }
                Ok(Expr::Name(name))
            }
            _ => self.fail("expected an expression"),
        }
    }
}

fn function_arity(name: &str) -> Option<std::ops::RangeInclusive<usize>> {
    Some(match name {
        "abs" | "floor" | "ceil" | "round" | "sqrt" | "sin" | "cos" | "sign" | "state" => 1..=1,
        "min" | "max" => 2..=8,
        "clamp" | "lerp" => 3..=3,
        _ => return None,
    })
}

fn numeric_property(name: &str) -> Option<Property> {
    Some(match name {
        "x" => Property::X,
        "y" => Property::Y,
        "rotation" => Property::Rotation,
        "scaleX" => Property::ScaleX,
        "scaleY" => Property::ScaleY,
        "opacity" => Property::Opacity,
        "width" => Property::Width,
        "height" => Property::Height,
        "radius" => Property::Radius,
        "fontSize" => Property::FontSize,
        "motionProgress" => Property::MotionProgress,
        _ => return None,
    })
}

/// Parse a script (no project checks; see `Project::validate`).
pub fn compile(source: &str) -> Result<Program, ScriptError> {
    if source.len() > crate::limits::LIMITS.behavior_source_bytes {
        return Err(ScriptError {
            line: 1,
            message: "script longer than 64 KiB".into(),
        });
    }
    let toks = lex(source)?;
    Parser {
        toks,
        pos: 0,
        nodes: 0,
        depth: 0,
    }
    .program()
}

// ------------------------------------------------------------ interpreter

/// What a script can read from its host.
pub struct ScriptEnv<'a> {
    pub variables: &'a BTreeMap<String, serde_json::Value>,
    /// Current state per machine.
    pub states: &'a BTreeMap<String, String>,
    pub dt: f64,
    pub time: f64,
    pub pointer: Option<[f64; 2]>,
}

/// Result of one run: actions in order, steps used, and the error that ended it early.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunOutcome {
    pub actions: Vec<Action>,
    pub steps: u32,
    pub error: Option<String>,
}

struct Run<'a> {
    env: &'a ScriptEnv<'a>,
    local: BTreeMap<String, Value>,
    steps: u32,
    budget: u32,
    actions: Vec<Action>,
}

type Eval<T> = Result<T, String>;

impl Run<'_> {
    fn step(&mut self) -> Eval<()> {
        self.steps += 1;
        if self.steps > self.budget {
            return Err("script step budget exceeded".into());
        }
        Ok(())
    }
    fn lookup(&self, name: &str) -> Eval<Value> {
        if let Some(v) = self.local.get(name) {
            return Ok(v.clone());
        }
        match name {
            "dt" => return Ok(Value::Number(self.env.dt)),
            "time" => return Ok(Value::Number(self.env.time)),
            "pointerX" => return Ok(Value::Number(self.env.pointer.map_or(0.0, |p| p[0]))),
            "pointerY" => return Ok(Value::Number(self.env.pointer.map_or(0.0, |p| p[1]))),
            "pointerInside" => return Ok(Value::Bool(self.env.pointer.is_some())),
            _ => {}
        }
        self.env
            .variables
            .get(name)
            .and_then(Value::from_json)
            .ok_or_else(|| format!("unknown or non-scalar variable {name}"))
    }
    fn num(&mut self, e: &Expr) -> Eval<f64> {
        match self.eval(e)? {
            Value::Number(n) => Ok(n),
            Value::Bool(b) => Ok(f64::from(u8::from(b))),
            Value::Str(_) => Err("expected a number".into()),
        }
    }
    fn eval(&mut self, e: &Expr) -> Eval<Value> {
        self.step()?;
        Ok(match e {
            Expr::Num(n) => Value::Number(*n),
            Expr::Bool(b) => Value::Bool(*b),
            Expr::Str(s) => Value::Str(s.clone()),
            Expr::Name(n) => self.lookup(n)?,
            Expr::Unary('-', inner) => Value::Number(-self.num(inner)?),
            Expr::Unary(_, inner) => Value::Bool(!self.eval(inner)?.truthy()),
            Expr::Binary(op, a, b) => match *op {
                "&&" => Value::Bool(self.eval(a)?.truthy() && self.eval(b)?.truthy()),
                "||" => Value::Bool(self.eval(a)?.truthy() || self.eval(b)?.truthy()),
                "==" | "!=" => {
                    let (x, y) = (self.eval(a)?, self.eval(b)?);
                    let same = match (&x, &y) {
                        (Value::Number(p), Value::Number(q)) => p == q,
                        _ => x == y,
                    };
                    Value::Bool(same == (*op == "=="))
                }
                _ => {
                    let (x, y) = (self.num(a)?, self.num(b)?);
                    match *op {
                        "<" => Value::Bool(x < y),
                        "<=" => Value::Bool(x <= y),
                        ">" => Value::Bool(x > y),
                        ">=" => Value::Bool(x >= y),
                        "+" => Value::Number(x + y),
                        "-" => Value::Number(x - y),
                        "*" => Value::Number(x * y),
                        "/" => Value::Number(if y == 0.0 { 0.0 } else { x / y }),
                        _ => Value::Number(if y == 0.0 { 0.0 } else { x % y }),
                    }
                }
            },
            Expr::Call(name, args) => {
                if name == "state" {
                    let Expr::Name(machine) = &args[0] else {
                        return Err("state() takes a machine name".into());
                    };
                    return self
                        .env
                        .states
                        .get(machine)
                        .map(|s| Value::Str(s.clone()))
                        .ok_or_else(|| format!("unknown machine {machine}"));
                }
                let mut n = Vec::with_capacity(args.len());
                for a in args {
                    n.push(self.num(a)?);
                }
                Value::Number(match name.as_str() {
                    "abs" => n[0].abs(),
                    "floor" => n[0].floor(),
                    "ceil" => n[0].ceil(),
                    "round" => n[0].round(),
                    "sqrt" => n[0].max(0.0).sqrt(),
                    "sin" => n[0].to_radians().sin(),
                    "cos" => n[0].to_radians().cos(),
                    "sign" => {
                        if n[0] > 0.0 {
                            1.0
                        } else if n[0] < 0.0 {
                            -1.0
                        } else {
                            0.0
                        }
                    }
                    "min" => n.iter().copied().fold(f64::INFINITY, f64::min),
                    "max" => n.iter().copied().fold(f64::NEG_INFINITY, f64::max),
                    "clamp" => n[0].max(n[1]).min(n[2]),
                    _ => n[0] + (n[1] - n[0]) * n[2],
                })
            }
        })
    }
    fn push(&mut self, a: Action) -> Eval<()> {
        if self.actions.len() >= SCRIPT_MAX_ACTIONS {
            return Err("script emitted more than 1000 actions".into());
        }
        self.actions.push(a);
        Ok(())
    }
    fn finite(&mut self, e: &Expr, what: &str) -> Eval<f64> {
        let v = self.num(e)?;
        if v.is_finite() && v.abs() <= 1e7 {
            Ok(v)
        } else {
            Err(format!("{what} must be finite and within +/- 10000000"))
        }
    }
    fn exec(&mut self, body: &[Stmt]) -> Eval<()> {
        for s in body {
            self.step()?;
            match s {
                Stmt::Set(name, e) => {
                    let mut v = self.eval(e)?;
                    if let Value::Number(n) = v {
                        if !(n.is_finite() && n.abs() <= 1e7) {
                            return Err(format!(
                                "{name}: value must be finite and within +/- 10000000"
                            ));
                        }
                        v = Value::Number(n);
                    }
                    let json = v.to_json();
                    self.local.insert(name.clone(), v);
                    self.push(Action::SetVariable {
                        name: name.clone(),
                        value: json,
                    })?;
                }
                Stmt::Play(c) => self.push(Action::PlayClip { clip_id: c.clone() })?,
                Stmt::Stop(c) => self.push(Action::StopClip { clip_id: c.clone() })?,
                Stmt::Fade(c, w, d) => {
                    let weight = self.num(w)?.clamp(0.0, 1.0);
                    let duration = self.finite(d, "fade duration")?.max(0.0);
                    self.push(Action::BlendClip {
                        clip_id: c.clone(),
                        weight,
                        duration,
                    })?
                }
                Stmt::Emit(name, target) => self.push(Action::Emit {
                    event: Event {
                        name: name.clone(),
                        target: target.clone(),
                    },
                })?,
                Stmt::Prop(node, property, e) => {
                    let mut v = self.finite(e, "property value")?;
                    if matches!(property, Property::Opacity | Property::MotionProgress) {
                        v = v.clamp(0.0, 1.0);
                    }
                    if matches!(
                        property,
                        Property::Width | Property::Height | Property::Radius | Property::FontSize
                    ) {
                        v = v.max(0.0);
                    }
                    self.push(Action::SetProperty {
                        node_id: node.clone(),
                        property: *property,
                        value: AnimValue::Number(v),
                    })?
                }
                Stmt::Sound(a) => self.push(Action::PlayAudio {
                    asset_id: a.clone(),
                })?,
                Stmt::If(cond, then, otherwise) => {
                    if self.eval(cond)?.truthy() {
                        self.exec(then)?;
                    } else {
                        self.exec(otherwise)?;
                    }
                }
            }
        }
        Ok(())
    }
}

impl Program {
    /// Run every rule matching `trigger` (event rules match name and, when the
    /// rule names one, target). Stops at the first error; actions emitted
    /// before it are kept. `budget` caps the steps of this call.
    pub fn run(&self, trigger: &Trigger, env: &ScriptEnv<'_>, budget: u32) -> RunOutcome {
        let mut run = Run {
            env,
            local: BTreeMap::new(),
            steps: 0,
            budget: budget.min(SCRIPT_STEPS_PER_RUN),
            actions: vec![],
        };
        let mut error = None;
        for rule in &self.rules {
            let matches = match (&rule.trigger, trigger) {
                (Trigger::Start, Trigger::Start) | (Trigger::Frame, Trigger::Frame) => true,
                (Trigger::Event { name, target }, Trigger::Event { name: n, target: t }) => {
                    name == n && (target.is_none() || target == t)
                }
                _ => false,
            };
            if !matches {
                continue;
            }
            let result = (|| {
                if let Some(cond) = &rule.when {
                    if !run.eval(cond)?.truthy() {
                        return Ok(());
                    }
                }
                run.exec(&rule.body)
            })();
            if let Err(e) = result {
                error = Some(e);
                break;
            }
        }
        RunOutcome {
            actions: run.actions,
            steps: run.steps,
            error,
        }
    }
    pub fn has_frame_rules(&self) -> bool {
        self.rules.iter().any(|r| r.trigger == Trigger::Frame)
    }
    /// Every statement, depth first (for validation).
    fn statements(&self) -> Vec<&Stmt> {
        let mut out = vec![];
        let mut stack: Vec<&Stmt> = self
            .rules
            .iter()
            .flat_map(|r| r.body.iter().rev())
            .collect();
        while let Some(s) = stack.pop() {
            out.push(s);
            if let Stmt::If(_, a, b) = s {
                stack.extend(a.iter().chain(b).rev());
            }
        }
        out
    }
}

impl Project {
    /// Compile every behavior; errors name the behavior and line.
    pub fn compile_behaviors(&self) -> Result<Vec<(String, Program)>, DocumentError> {
        self.behaviors
            .iter()
            .map(|b| {
                compile(&b.source)
                    .map(|p| (b.id.clone(), p))
                    .map_err(|e| DocumentError(format!("behavior {}: {e}", b.id)))
            })
            .collect()
    }
    pub(crate) fn validate_behaviors(&self) -> Result<(), DocumentError> {
        if self.behaviors.is_empty() {
            return Ok(());
        }
        // Lookups by map: a hostile file may have many statements and nodes.
        let clips: std::collections::HashMap<&str, &Clip> =
            self.clips.iter().map(|c| (c.id.as_str(), c)).collect();
        let nodes: std::collections::HashMap<&str, &Node> =
            self.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
        let bones: std::collections::HashSet<&str> =
            self.bones.iter().map(|b| b.id.as_str()).collect();
        let assets: std::collections::HashSet<&str> =
            self.audio_assets.iter().map(|a| a.id.as_str()).collect();
        let fail = |id: &str, m: String| DocumentError(format!("behavior {id}: {m}"));
        for (id, program) in self.compile_behaviors()? {
            for s in program.statements() {
                match s {
                    Stmt::Set(name, _) => {
                        if !self
                            .variables
                            .get(name)
                            .is_some_and(|v| v.is_number() || v.is_boolean() || v.is_string())
                        {
                            return Err(fail(&id, format!("set {name}: declare it as a number, boolean or string variable")));
                        }
                    }
                    Stmt::Play(c) | Stmt::Stop(c) => {
                        if !clips.contains_key(c.as_str()) {
                            return Err(fail(&id, format!("unknown clip {c}")));
                        }
                    }
                    Stmt::Fade(c, _, _) => {
                        if !clips
                            .get(c.as_str())
                            .is_some_and(|c| c.blend_mode != BlendMode::Override)
                        {
                            return Err(fail(
                                &id,
                                format!("fade {c}: needs a weighted or additive clip"),
                            ));
                        }
                    }
                    Stmt::Prop(node, property, _) => {
                        let ok = bones.contains(node.as_str())
                            && matches!(property, Property::X | Property::Y | Property::Rotation)
                            || nodes
                                .get(node.as_str())
                                .is_some_and(|n| n.property_value(*property).is_some());
                        if !ok {
                            return Err(fail(
                                &id,
                                format!("prop {node}.{property:?}: unknown node or property"),
                            ));
                        }
                    }
                    Stmt::Sound(a) => {
                        if !assets.contains(a.as_str()) {
                            return Err(fail(&id, format!("unknown audio asset {a}")));
                        }
                    }
                    Stmt::Emit(..) | Stmt::If(..) => {}
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(
        vars: &'a BTreeMap<String, serde_json::Value>,
        states: &'a BTreeMap<String, String>,
    ) -> ScriptEnv<'a> {
        ScriptEnv {
            variables: vars,
            states,
            dt: 0.5,
            time: 2.0,
            pointer: None,
        }
    }

    #[test]
    fn parses_and_runs_rules() {
        let p = compile(
            "on start { set speed = 1 + 2 * 3; }\n\
             on frame when speed > 0 { set speed = max(0, speed - dt); if speed < 7 { play walk; } }\n\
             on click(btn) { fade walk to 0.25 over 0.5; emit greet(btn); prop dot.opacity = 2; }",
        )
        .unwrap();
        let vars: BTreeMap<_, _> = [("speed".to_string(), serde_json::json!(7.0))].into();
        let states = BTreeMap::new();
        let out = p.run(&Trigger::Start, &env(&vars, &states), 1000);
        assert_eq!(
            out.actions,
            vec![Action::SetVariable {
                name: "speed".into(),
                value: serde_json::json!(7.0)
            }]
        );
        let out = p.run(&Trigger::Frame, &env(&vars, &states), 1000);
        assert_eq!(out.actions.len(), 2);
        assert_eq!(
            out.actions[1],
            Action::PlayClip {
                clip_id: "walk".into()
            }
        );
        let click = Trigger::Event {
            name: "click".into(),
            target: Some("btn".into()),
        };
        let out = p.run(&click, &env(&vars, &states), 1000);
        assert_eq!(out.error, None);
        assert_eq!(
            out.actions[2],
            Action::SetProperty {
                node_id: "dot".into(),
                property: Property::Opacity,
                value: AnimValue::Number(1.0)
            }
        );
        let other = Trigger::Event {
            name: "click".into(),
            target: Some("elsewhere".into()),
        };
        assert!(p.run(&other, &env(&vars, &states), 1000).actions.is_empty());
    }

    #[test]
    fn budget_and_limits_hold() {
        // Every statement and expression node costs a step.
        let source = format!("on start {{ {} }}", "set x = 1 + 1;".repeat(200));
        let p = compile(&source).unwrap();
        assert!(compile(&format!("on start {{ set x = {}1; }}", "1 + ".repeat(500))).is_err());
        let vars: BTreeMap<_, _> = [("x".to_string(), serde_json::json!(0))].into();
        let states = BTreeMap::new();
        let out = p.run(&Trigger::Start, &env(&vars, &states), 100);
        assert_eq!(out.error.as_deref(), Some("script step budget exceeded"));
        assert!(compile(&format!(
            "on start {{ set x = {}1{}; }}",
            "(".repeat(200),
            ")".repeat(200)
        ))
        .is_err());
        assert!(compile(&format!("on start {{ set x = {}0; }}", "-".repeat(200))).is_err());
        assert!(compile("on start { while }").is_err());
        assert!(compile("on start { set x = \"a\\\"b\"; }").is_err());
        assert!(compile("on start { set x = eval(1); }").is_err());
        assert!(compile(&"on start { emit e; }".repeat(20_000)).is_err());
    }

    #[test]
    fn errors_report_lines() {
        let e = compile("on start {\n  set = 1;\n}").unwrap_err();
        assert_eq!(e.line, 2);
    }
}
