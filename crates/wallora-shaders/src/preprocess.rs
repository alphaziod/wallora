//! A small C-style preprocessor for the shader dialect of the original engine: `#include`,
//! object- and function-like `#define` (with `##`), `#undef`, `#if/#ifdef/#ifndef/#elif/#else/#endif`.
//!
//! Differences with C, on purpose: arguments are macro-expanded before `##` pasting (so a texture
//! name hidden behind a macro still gets its sampler suffix), and unknown directives are dropped.

use serde_json::Value as Json;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone)]
pub enum Macro {
    Object(String),
    Function(Vec<String>, String),
}

/// Comment annotations found while reading the files.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Annotations {
    /// `uniform … name; // {json}`
    #[serde(with = "as_json_text")]
    pub uniforms: HashMap<String, Json>,
    /// `// [COMBO] {json}`
    #[serde(with = "as_json_text")]
    pub combos: Vec<Json>,
}

/// JSON values kept as their text: compact binary formats (the shader cache) cannot hold a value
/// whose shape is only known when it is read.
mod as_json_text {
    use serde::{de::DeserializeOwned, Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<T: Serialize, S: Serializer>(value: &T, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&serde_json::to_string(value).map_err(serde::ser::Error::custom)?)
    }

    pub fn deserialize<'de, T: DeserializeOwned, D: Deserializer<'de>>(d: D) -> Result<T, D::Error> {
        serde_json::from_str(&String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

pub struct Preprocessor<'a> {
    include: &'a dyn Fn(&str) -> Option<String>,
    pub macros: HashMap<String, Macro>,
    pub annotations: Annotations,
    depth: usize,
}

pub type Error = String;

impl<'a> Preprocessor<'a> {
    pub fn new(include: &'a dyn Fn(&str) -> Option<String>) -> Self {
        Self { include, macros: HashMap::new(), annotations: Annotations::default(), depth: 0 }
    }

    pub fn define(&mut self, name: &str, value: &str) {
        self.macros.insert(name.to_string(), Macro::Object(value.to_string()));
    }

    /// Defines every line `#define …` of `src` (a prelude), without output.
    pub fn define_all(&mut self, src: &str) -> Result<(), Error> {
        self.run(src).map(|_| ())
    }

    pub fn run(&mut self, src: &str) -> Result<String, Error> {
        self.depth += 1;
        if self.depth > 32 {
            return Err("#include nested too deeply".into());
        }
        self.scan_annotations(src);
        let src = strip_comments(&src.replace("\\\r\n", " ").replace("\\\n", " "));
        let mut out = String::with_capacity(src.len());
        // (this branch active, a branch was already taken, parent active)
        let mut stack: Vec<(bool, bool, bool)> = Vec::new();
        let active = |s: &Vec<(bool, bool, bool)>| s.last().is_none_or(|t| t.0);
        // Code lines are expanded together, so macro calls may span several lines.
        let mut pending = String::new();
        for line in src.lines() {
            let t = line.trim_start();
            if t.starts_with('#') && !pending.is_empty() {
                out.push_str(&self.expand(&pending, &mut HashSet::new())?);
                pending.clear();
            }
            if let Some(rest) = t.strip_prefix('#') {
                let rest = rest.trim_start();
                let (dir, arg) = rest.split_at(rest.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(rest.len()));
                let arg = arg.trim();
                match dir {
                    "if" | "ifdef" | "ifndef" => {
                        let parent = active(&stack);
                        let cond = parent
                            && match dir {
                                "if" => self.eval(arg)?,
                                "ifdef" => self.macros.contains_key(first_word(arg)),
                                _ => !self.macros.contains_key(first_word(arg)),
                            };
                        stack.push((cond, cond, parent));
                    }
                    "elif" => {
                        let top = stack.last().copied().ok_or("#elif without #if")?;
                        let cond = top.2 && !top.1 && self.eval(arg)?;
                        *stack.last_mut().unwrap() = (cond, top.1 || cond, top.2);
                    }
                    "else" => {
                        let top = stack.last().copied().ok_or("#else without #if")?;
                        *stack.last_mut().unwrap() = (top.2 && !top.1, true, top.2);
                    }
                    "endif" => {
                        // A stray `#endif` is ignored, as the engine's own compiler does.
                        stack.pop();
                    }
                    _ if !active(&stack) => {}
                    "define" => self.parse_define(arg)?,
                    "undef" => {
                        self.macros.remove(first_word(arg));
                    }
                    "include" => {
                        let name = arg.trim_matches(|c| c == '"' || c == '<' || c == '>');
                        let text = (self.include)(name).ok_or_else(|| format!("#include \"{name}\" not found"))?;
                        out.push_str(&self.run(&text)?);
                    }
                    "require" => {
                        // Engine-provided code (e.g. `LightingV1`): asked to the resolver as `<require>NAME`.
                        let name = format!("<require>{}", first_word(arg));
                        if !self.macros.contains_key(&name) {
                            self.macros.insert(name.clone(), Macro::Object(String::new()));
                            if let Some(text) = (self.include)(&name) {
                                out.push_str(&self.run(&text)?);
                            }
                        }
                    }
                    // `#version`, `#extension`, `#pragma`: ignored.
                    _ => {}
                }
                out.push('\n');
            } else if active(&stack) {
                pending.push_str(line);
                pending.push('\n');
            } else {
                out.push('\n');
            }
        }
        out.push_str(&self.expand(&pending, &mut HashSet::new())?);
        self.depth -= 1;
        if !stack.is_empty() && self.depth == 0 {
            return Err("missing #endif".into());
        }
        Ok(out)
    }

    fn scan_annotations(&mut self, src: &str) {
        for line in src.lines() {
            let Some(i) = line.find("//") else { continue };
            let (code, comment) = (line[..i].trim(), line[i + 2..].trim());
            if let Some(json) = comment.strip_prefix("[COMBO]") {
                if let Ok(v) = serde_json::from_str(json.trim()) {
                    self.annotations.combos.push(v);
                }
            } else if code.starts_with("uniform") && comment.starts_with('{') {
                let name = code.trim_end_matches(';').split_whitespace().last().unwrap_or("");
                let name = name.split('[').next().unwrap_or(name);
                if let Ok(v) = serde_json::from_str(comment) {
                    self.annotations.uniforms.insert(name.to_string(), v);
                }
            }
        }
    }

    fn parse_define(&mut self, arg: &str) -> Result<(), Error> {
        let name_end = arg.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(arg.len());
        let name = &arg[..name_end];
        if name.is_empty() {
            return Err(format!("bad #define {arg}"));
        }
        let rest = &arg[name_end..];
        if let Some(params) = rest.strip_prefix('(') {
            let close = params.find(')').ok_or_else(|| format!("bad #define {arg}"))?;
            let list = params[..close].split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect();
            self.macros.insert(name.into(), Macro::Function(list, params[close + 1..].trim().to_string()));
        } else {
            self.macros.insert(name.into(), Macro::Object(rest.trim().to_string()));
        }
        Ok(())
    }

    /// Expands macros in a piece of code. `hide` holds the macros being expanded (no recursion).
    pub fn expand(&self, text: &str, hide: &mut HashSet<String>) -> Result<String, Error> {
        let b = text.as_bytes();
        let mut out = String::with_capacity(text.len());
        let mut i = 0;
        while i < b.len() {
            let c = b[i];
            if c.is_ascii_digit() || (c == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit)) {
                let s = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'.' || b[i] == b'_') {
                    i += 1;
                }
                out.push_str(&text[s..i]);
            } else if c.is_ascii_alphabetic() || c == b'_' {
                let s = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1;
                }
                let word = &text[s..i];
                match self.macros.get(word) {
                    Some(m) if !hide.contains(word) => match m {
                        Macro::Object(body) => {
                            // An alias of a function-like macro (`#define BlendLighten BlendLightenf`):
                            // the arguments come from the text after it, so expand the alias in place.
                            let alias = body.trim();
                            if let Some(Macro::Function(..)) = self.macros.get(alias)
                                && !hide.contains(alias)
                            {
                                // (`word` is not hidden: the rest of the text may use the alias again.)
                                let rest = format!("{alias}{}", &text[i..]);
                                out.push_str(&self.expand(&rest, hide)?);
                                return Ok(out);
                            }
                            hide.insert(word.to_string());
                            out.push_str(&self.expand(body, hide)?);
                            hide.remove(word);
                        }
                        Macro::Function(params, body) => {
                            let mut j = i;
                            while j < b.len() && b[j].is_ascii_whitespace() {
                                j += 1;
                            }
                            if b.get(j) != Some(&b'(') {
                                out.push_str(word);
                                continue;
                            }
                            let (args, end) = split_args(text, j)?;
                            i = end;
                            let args: Vec<String> =
                                args.iter().map(|a| self.expand(a, hide)).collect::<Result<_, _>>()?;
                            // Extra arguments are ignored (the engine has 2- and 3-argument forms of some helpers).
                            if args.len() < params.len() && !(params.is_empty() && args.len() == 1 && args[0].trim().is_empty()) {
                                return Err(format!("macro {word} expects {} arguments, got {}", params.len(), args.len()));
                            }
                            let body = substitute(body, params, &args);
                            hide.insert(word.to_string());
                            out.push_str(&self.expand(&body, hide)?);
                            hide.remove(word);
                        }
                    },
                    _ => out.push_str(word),
                }
            } else {
                let ch = text[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
            }
        }
        Ok(out)
    }

    fn eval(&self, expr: &str) -> Result<bool, Error> {
        // `defined X` / `defined(X)` first, then macros, then unknown identifiers are 0.
        let re = regex_defined();
        // Trailing junk the engine tolerates (`#elif AUDIOSAMPLES == 32;`).
        let expr = expr.trim_end().trim_end_matches(';');
        let replaced = re.replace_all(expr, |c: &regex::Captures| {
            if self.macros.contains_key(&c[1]) { "1" } else { "0" }.to_string()
        });
        let expanded = self.expand(&replaced, &mut HashSet::new())?;
        let tokens = tokenize(&expanded)?;
        let mut p = ExprParser { t: &tokens, i: 0 };
        let v = p.expr(0)?;
        if p.i != tokens.len() {
            return Err(format!("bad #if expression: {expr}"));
        }
        Ok(v != 0)
    }
}

fn regex_defined() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"defined\s*\(?\s*(\w+)\s*\)?").unwrap())
}

fn first_word(s: &str) -> &str {
    s.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').next().unwrap_or("")
}

/// Splits `(a, f(b, c), d)` starting at the opening parenthesis; returns the arguments and the index after `)`.
fn split_args(text: &str, open: usize) -> Result<(Vec<String>, usize), Error> {
    let b = text.as_bytes();
    let (mut depth, mut start, mut args) = (0, open + 1, Vec::new());
    for (k, &c) in b.iter().enumerate().skip(open) {
        match c {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    args.push(text[start..k].to_string());
                    return Ok((args, k + 1));
                }
            }
            b',' if depth == 1 => {
                args.push(text[start..k].to_string());
                start = k + 1;
            }
            _ => {}
        }
    }
    Err("unbalanced macro call (arguments must be on one line)".into())
}

/// Replaces parameters by arguments in a macro body, and applies `##`.
fn substitute(body: &str, params: &[String], args: &[String]) -> String {
    let b = body.as_bytes();
    let mut out = String::new();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_alphabetic() || b[i] == b'_' {
            let s = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            let w = &body[s..i];
            match params.iter().position(|p| p == w) {
                Some(k) => out.push_str(args[k].trim()),
                None => out.push_str(w),
            }
        } else {
            let ch = body[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    // Token pasting: remove `##` and the spaces around it.
    while let Some(k) = out.find("##") {
        let l = out[..k].trim_end().len();
        let r = k + 2 + (out[k + 2..].len() - out[k + 2..].trim_start().len());
        out.replace_range(l..r, "");
    }
    out
}

fn strip_comments(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut chars = src.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '/' && chars.peek() == Some(&'/') {
            for c in chars.by_ref() {
                if c == '\n' {
                    out.push('\n');
                    break;
                }
            }
        } else if c == '/' && chars.peek() == Some(&'*') {
            chars.next();
            let mut prev = ' ';
            for c in chars.by_ref() {
                if c == '\n' {
                    out.push('\n'); // keep line numbers
                }
                if prev == '*' && c == '/' {
                    break;
                }
                prev = c;
            }
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(i64),
    Op(&'static str),
}

fn tokenize(s: &str) -> Result<Vec<Tok>, Error> {
    const OPS: [&str; 22] = [
        "||", "&&", "==", "!=", "<=", ">=", "<<", ">>", "(", ")", "!", "~", "+", "-", "*", "/", "%", "<", ">", "&", "|", "^",
    ];
    let mut t = Vec::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
        } else if c.is_ascii_digit() || c == b'.' {
            let st = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'.') {
                i += 1;
            }
            let lit = s[st..i].trim_end_matches(['u', 'U', 'l', 'L', 'f', 'F']);
            let v = lit.parse::<i64>().ok().or_else(|| lit.parse::<f64>().ok().map(|f| f as i64));
            t.push(Tok::Num(v.ok_or_else(|| format!("bad number {lit}"))?));
        } else if c.is_ascii_alphabetic() || c == b'_' {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            t.push(Tok::Num(0)); // unknown identifier
        } else {
            let op = OPS.iter().find(|o| s[i..].starts_with(**o)).ok_or_else(|| format!("bad character in #if: {}", c as char))?;
            t.push(Tok::Op(op));
            i += op.len();
        }
    }
    Ok(t)
}

struct ExprParser<'a> {
    t: &'a [Tok],
    i: usize,
}

impl ExprParser<'_> {
    fn prec(op: &str) -> Option<u8> {
        Some(match op {
            "||" => 1,
            "&&" => 2,
            "|" => 3,
            "^" => 4,
            "&" => 5,
            "==" | "!=" => 6,
            "<" | ">" | "<=" | ">=" => 7,
            "<<" | ">>" => 8,
            "+" | "-" => 9,
            "*" | "/" | "%" => 10,
            _ => return None,
        })
    }

    fn unary(&mut self) -> Result<i64, Error> {
        match self.t.get(self.i).cloned() {
            Some(Tok::Num(n)) => {
                self.i += 1;
                Ok(n)
            }
            Some(Tok::Op(op)) => {
                self.i += 1;
                match op {
                    "(" => {
                        let v = self.expr(0)?;
                        if self.t.get(self.i) != Some(&Tok::Op(")")) {
                            return Err("missing ) in #if".into());
                        }
                        self.i += 1;
                        Ok(v)
                    }
                    "!" => Ok((self.unary()? == 0) as i64),
                    "-" => Ok(-self.unary()?),
                    "+" => self.unary(),
                    "~" => Ok(!self.unary()?),
                    _ => Err(format!("unexpected {op} in #if")),
                }
            }
            None => Err("empty #if expression".into()),
        }
    }

    fn expr(&mut self, min: u8) -> Result<i64, Error> {
        let mut l = self.unary()?;
        while let Some(Tok::Op(op)) = self.t.get(self.i).cloned() {
            let Some(p) = Self::prec(op) else { break };
            if p <= min {
                break;
            }
            self.i += 1;
            let r = self.expr(p)?;
            l = match op {
                "||" => ((l != 0) || (r != 0)) as i64,
                "&&" => ((l != 0) && (r != 0)) as i64,
                "|" => l | r,
                "^" => l ^ r,
                "&" => l & r,
                "==" => (l == r) as i64,
                "!=" => (l != r) as i64,
                "<" => (l < r) as i64,
                ">" => (l > r) as i64,
                "<=" => (l <= r) as i64,
                ">=" => (l >= r) as i64,
                "<<" => l.wrapping_shl(r as u32),
                ">>" => l.wrapping_shr(r as u32),
                "+" => l.wrapping_add(r),
                "-" => l.wrapping_sub(r),
                "*" => l.wrapping_mul(r),
                "/" => l.checked_div(r).unwrap_or(0),
                _ => l.checked_rem(r).unwrap_or(0),
            };
        }
        Ok(l)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pp(src: &str) -> String {
        let inc = |_: &str| None;
        let mut p = Preprocessor::new(&inc);
        p.run(src).unwrap().split_whitespace().collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn alias_of_function_macro() {
        let out = pp("#define Lf(a, b) max(b, a)\n#define L Lf\nfloat x = L(1.0, 2.0) + L(3.0, 4.0);\n");
        assert!(out.contains("max(2.0, 1.0) + max(4.0, 3.0)"), "{out}");
    }

    #[test]
    fn conditions_and_macros() {
        assert_eq!(pp("#define A 2\n#if A > 1 && !B\nyes\n#else\nno\n#endif"), "yes");
        assert_eq!(pp("#if X\na\n#elif defined(Y) || 1\nb\n#else\nc\n#endif"), "b");
        assert_eq!(pp("#define F(t, u) tex(t, t##_s, u)\n#define T g_T6\nF(T, uv)"), "tex(g_T6, g_T6_s, uv)");
        assert_eq!(pp("#define M(a,b) ((a)*(b))\nM(x + 1, f(y, z))"), "((x + 1)*(f(y, z)))");
        assert_eq!(pp("#ifdef Q\nq\n#endif\n/* c */ w // d"), "w");
    }
}
