//! SFrame `fx_expr` formulas from StringResource, parsed as data.

#[derive(Debug, Clone, Copy)]
enum Token<'a> {
    Word(&'a str),
    Text(&'a str),
    Symbol(char),
}

fn tokens(source: &str) -> Option<Vec<Token<'_>>> {
    let mut tokens = Vec::new();
    let mut rest = source;
    while let Some(ch) = rest.chars().next() {
        if ch.is_whitespace() {
            rest = &rest[ch.len_utf8()..];
        } else if ch == '\'' {
            let (part, tail) = rest[1..].split_once('\'').unwrap_or((&rest[1..], ""));
            if !part.is_empty() {
                tokens.push(Token::Text(part));
            }
            rest = tail;
        } else if "()+-*/&,$".contains(ch) {
            tokens.push(Token::Symbol(ch));
            rest = &rest[1..];
        } else {
            let len = rest.bytes().take_while(|&b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.')).count();
            if len == 0 {
                return None;
            }
            tokens.push(Token::Word(&rest[..len]));
            rest = &rest[len..];
        }
    }
    Some(tokens)
}

pub(super) fn string_ids(source: &str) -> Vec<i32> {
    let mut ids: Vec<_> = tokens(source)
        .into_iter()
        .flat_map(|tokens| {
            tokens
                .windows(2)
                .filter_map(|pair| match pair {
                    [Token::Symbol('$'), Token::Word(id)] => id.parse().ok(),
                    _ => None,
                })
                .collect::<Vec<_>>()
        })
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

enum Expression<'a> {
    Word(&'a str),
    Text(&'a str),
    Operator(char, Vec<Self>),
    Call(&'a str, Vec<Self>),
    Group(Vec<Self>),
    Delimiter,
}

impl<'a> Expression<'a> {
    fn attach(&mut self, child: Self) {
        match self {
            Self::Call(name, args) if expanded_function(name) => {
                if let Self::Group(parameters) = child {
                    args.extend(parameters.into_iter().rev());
                }
            }
            Self::Call(.., args) | Self::Group(args) | Self::Operator(_, args) => args.push(child),
            // Release SFrame's numeric and string nodes ignore an attempted child.
            _ => {}
        }
    }
}

fn expanded_function(name: &str) -> bool {
    matches!(
        name,
        "if" | "signedif"
            | "unsignedif"
            | "onesignedif"
            | "int"
            | "signedint"
            | "absint"
            | "float"
            | "signedfloat"
            | "absfloat"
            | "rep"
    )
}

fn named_function(name: &str) -> bool {
    matches!(
        name,
        "tenacitydb.nameid"
            | "skilldb.nameid"
            | "itemdb.nameid"
            | "itemdb.item"
            | "racename"
            | "attributename"
            | "descentname"
            | "bitsetname_a"
            | "bitsetname_b"
    )
}

fn attach_or_push<'a>(frame: &mut Vec<Expression<'a>>, value: Expression<'a>) {
    match frame.last_mut() {
        None | Some(Expression::Delimiter) => frame.push(value),
        Some(parent) => parent.attach(value),
    }
}

fn compile(source: &str) -> Option<Option<Expression<'_>>> {
    if source.len() > 16_384 {
        return None;
    }
    let tokens = tokens(source)?;
    let mut frames: Vec<Vec<Expression<'_>>> = vec![Vec::new()];
    for token in tokens {
        let Some(current) = frames.last_mut() else { break };
        match token {
            Token::Symbol('(') => {
                if frames.len() >= 96 {
                    return None;
                }
                frames.push(Vec::new());
            }
            Token::Symbol(')') => {
                let group = Expression::Group(
                    frames.pop()?.into_iter().rev().filter(|part| !matches!(part, Expression::Delimiter)).collect(),
                );
                if let Some(destination) = frames.last_mut() {
                    attach_or_push(destination, group);
                    if matches!(destination.last(), Some(Expression::Call(..))) {
                        let call = destination.pop()?;
                        if let Some(parent @ Expression::Operator(..)) = destination.last_mut() {
                            parent.attach(call);
                        } else {
                            destination.push(call);
                        }
                    }
                }
            }
            Token::Symbol(',') => current.push(Expression::Delimiter),
            Token::Symbol(operator @ ('+' | '-' | '*' | '/' | '&')) => {
                // The native stack consumes the preceding expression, with no infix precedence.
                let left = current.pop().unwrap_or(Expression::Text(""));
                current.push(Expression::Operator(operator, vec![left]));
            }
            Token::Symbol('$') => current.push(Expression::Call("$", Vec::new())),
            Token::Word(name) if expanded_function(name) || named_function(name) => {
                current.push(Expression::Call(name, Vec::new()))
            }
            Token::Word(name) => attach_or_push(current, Expression::Word(name)),
            Token::Text(text) => attach_or_push(current, Expression::Text(text)),
            _ => return None,
        }
    }
    // C++ Compiler::result selects only the last value on the innermost stack.
    Some(frames.pop().and_then(|mut frame| frame.pop()))
}

#[derive(Debug, Default)]
pub(super) enum Value {
    #[default]
    Empty,
    Integer(i32),
    Number(f32),
    Text(String),
    // Named attributes have separate numeric (id) and display forms in EqExpr.
    Named(i32, String),
    Formatted(f32, String),
}

impl Value {
    fn number(&self) -> f32 {
        match self {
            Self::Empty => 0.0,
            Self::Integer(value) | Self::Named(value, _) => *value as f32,
            Self::Number(value) | Self::Formatted(value, _) => *value,
            Self::Text(text) => parse_number(text),
        }
    }

    fn integer(&self) -> i32 {
        match self {
            Self::Integer(value) | Self::Named(value, _) => *value,
            other => other.number() as i32,
        }
    }

    fn text(self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Integer(value) => value.to_string(),
            Self::Number(value) => format!("{value:.6}"),
            Self::Text(text) | Self::Named(_, text) | Self::Formatted(_, text) => text,
        }
    }
}

pub(super) trait Context {
    fn variable(&self, name: &str) -> Option<Value>;
    fn string(&self, id: i32) -> Value;
    fn function(&self, name: &str, id: i32) -> Option<Value>;
}

pub(super) fn render(source: &str, context: &impl Context) -> Option<String> {
    match compile(source)? {
        Some(expression) => evaluate(&expression, context, 0).map(Value::text),
        None => Some(String::new()),
    }
}

fn parse_number(text: &str) -> f32 {
    let text = text.trim_start();
    let len = text.bytes().take_while(|byte| matches!(byte, b'0'..=b'9' | b'.' | b'+' | b'-' | b'e' | b'E')).count();
    text[..len].parse().unwrap_or(0.0)
}

fn evaluate(expression: &Expression<'_>, context: &impl Context, depth: usize) -> Option<Value> {
    if depth > 256 {
        return None;
    }
    let eval = |node| evaluate(node, context, depth + 1);
    Some(match expression {
        Expression::Word(name) => context.variable(name).unwrap_or_else(|| Value::Number(parse_number(name))),
        Expression::Text(text) => Value::Text((*text).to_owned()),
        Expression::Delimiter => Value::Empty,
        Expression::Group(items) => match items.first() {
            Some(item) => eval(item)?,
            None => Value::Empty,
        },
        Expression::Operator(operator, items) => {
            if *operator == '&' {
                let mut text = String::new();
                for item in items {
                    text.push_str(&eval(item)?.text());
                }
                return Some(Value::Text(text));
            }
            let [left, right, ..] = &items[..] else { return Some(Value::Number(0.0)) };
            let a = eval(left)?.number();
            let b = eval(right)?.number();
            match operator {
                '+' => Value::Number(a + b),
                '-' => Value::Number(a - b),
                '*' => {
                    let product = a * b;
                    Value::Number(if product > 0.0 { product + 0.000005 } else { product })
                }
                '/' => Value::Number(if b == 0.0 { 0.0 } else { a / b }),
                _ => return None,
            }
        }
        Expression::Call(name, arguments) => {
            let get = |index| match arguments.get(index) {
                Some(value) => eval(value),
                None => Some(Value::Empty),
            };
            let first = get(0)?;
            match *name {
                "$" => context.string(first.integer()),
                "if" | "unsignedif" | "signedif" | "onesignedif" if arguments.is_empty() => Value::Empty,
                name @ ("if" | "unsignedif" | "signedif" | "onesignedif") => {
                    let number = first.number();
                    let selected = match name {
                        "if" => number != 0.0,
                        "unsignedif" => number > 0.0,
                        "signedif" => number >= 0.0,
                        _ => number >= 1.0,
                    };
                    get(if selected { 1 } else { 2 })?
                }
                name @ ("int" | "absint" | "signedint") => {
                    let mut number = first.integer();
                    if name == "absint" {
                        number = number.saturating_abs();
                    }
                    let text =
                        if name == "signedint" && number > 0 { format!("+{number}") } else { number.to_string() };
                    Value::Formatted(number as f32, text)
                }
                name @ ("float" | "absfloat" | "signedfloat") => {
                    let number = if name == "absfloat" { first.number().abs() } else { first.number() };
                    let digits = if arguments.len() > 1 { get(1)?.integer().clamp(0, 8) as usize } else { 4 };
                    let adjusted = if digits < 5 {
                        let scale = 10f32.powi(digits as i32);
                        (number * scale) as i32 as f32 / scale
                    } else {
                        number
                    };
                    let prefix = if name == "signedfloat" && number > 0.0 { "+" } else { "" };
                    Value::Formatted(number, format!("{prefix}{adjusted:.digits$}"))
                }
                "rep" => {
                    let mut text = first.text();
                    let (pairs, remaining) = arguments[arguments.len().min(1)..].as_chunks::<2>();
                    for [from, to] in pairs {
                        let find = eval(from)?.text();
                        if !find.is_empty() {
                            text = text.replace(&find, &eval(to)?.text());
                        }
                    }
                    if let Some(from) = remaining.first() {
                        let find = eval(from)?.text();
                        if !find.is_empty() {
                            text = text.replace(&find, "");
                        }
                    }
                    Value::Text(text)
                }
                name => context.function(name, first.integer())?,
            }
        }
    })
}
