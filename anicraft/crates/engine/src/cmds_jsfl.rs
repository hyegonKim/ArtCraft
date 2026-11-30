//! Clean-room Adobe Animate **JSFL (`JavaScript for Flash`)** automation script interpreter
//! (`script.run_jsfl`), executing `fl.getDocumentDOM()` / `an.getDocumentDOM()` document, scene,
//! timeline, layer, keyframe, selection, drawing, and `fl.trace(...)` workflows deterministically
//! as a single atomic undo step through [`Session::execute_nested`].

use std::collections::BTreeMap;

use anicraft_doc::LayerKind;
use serde_json::{Value, json};

use crate::params::opt_str;
use crate::{CommandSpec, EngineError, Result, Session};

const MAX_JSFL_BYTES: usize = 512 * 1024;
const MAX_JSFL_STEPS: usize = 50_000;
const MAX_CALL_DEPTH: usize = 64;
const MAX_TRACE_LINES: usize = 1_000;
const MAX_TRACE_CHARS: usize = 1_024;

pub fn specs() -> Vec<CommandSpec> {
    vec![CommandSpec {
        id: "script.run_jsfl",
        label: "Run Command…",
        menu: "Commands",
        shortcut: None,
        params: "{path?: a .jsfl command script file, source?: inline JSFL script (or text?)} runs an Adobe Animate JSFL automation script deterministically as one undo step → {executed, trace, scenes, layers, frames, frame, stage}",
        mutates: true,
        run: run_jsfl,
    }]
}

fn run_jsfl(s: &mut Session, p: &Value) -> Result<Value> {
    let (source, label) = load_jsfl_source(p)?;
    if source.len() > MAX_JSFL_BYTES {
        return Err(EngineError::Param(format!("a JSFL script is at most {} KiB", MAX_JSFL_BYTES / 1024)));
    }
    let tokens = lex(&source).map_err(EngineError::Param)?;
    let program = Parser::new(tokens).parse_program().map_err(EngineError::Param)?;

    let mut vm = JsflVm::new(s);
    vm.run_program(&program)?;
    let executed = vm.commands_executed;
    let trace = vm.trace;

    s.step_label = Some(label);
    let st = &s.doc.stage;
    Ok(json!({
        "executed": executed,
        "trace": trace,
        "scene": s.scene,
        "scenes": s.doc.scenes.len(),
        "layers": s.timeline().layers.len(),
        "frames": s.frame_count(),
        "frame": s.frame,
        "stage": {
            "width": st.width,
            "height": st.height,
            "fps": st.fps,
            "background": st.background.to_hex(),
        }
    }))
}

fn load_jsfl_source(p: &Value) -> Result<(String, String)> {
    if let Some(inline) = opt_str(p, "source")?.or(opt_str(p, "text")?) {
        return Ok((inline.to_string(), "Run JSFL Command".to_string()));
    }
    if let Some(raw_path) = opt_str(p, "path")?.filter(|s| !s.trim().is_empty()) {
        return read_jsfl_file(raw_path);
    }
    Err(EngineError::Param("pass 'path' (a .jsfl file) or 'source' (inline JSFL code)".into()))
}

#[cfg(not(target_arch = "wasm32"))]
fn read_jsfl_file(raw_path: &str) -> Result<(String, String)> {
    use std::io::Read;
    let path = std::path::Path::new(raw_path);
    let meta = std::fs::metadata(path)?;
    if !meta.is_file() {
        return Err(EngineError::Param(format!("'{}' is not a regular file", path.display())));
    }
    if meta.len() > MAX_JSFL_BYTES as u64 {
        return Err(EngineError::Param(format!("'{}' exceeds the {} KiB JSFL limit", path.display(), MAX_JSFL_BYTES / 1024)));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)?.take(MAX_JSFL_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_JSFL_BYTES {
        return Err(EngineError::Param(format!("'{}' exceeds the {} KiB JSFL limit", path.display(), MAX_JSFL_BYTES / 1024)));
    }
    let text = String::from_utf8(bytes).map_err(|_| EngineError::Param(format!("'{}' is not valid UTF-8 text", path.display())))?;
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Command").trim();
    let label = if stem.is_empty() { "Run JSFL Command".to_string() } else { format!("JSFL: {}", stem.chars().take(48).collect::<String>()) };
    Ok((text, label))
}

#[cfg(target_arch = "wasm32")]
fn read_jsfl_file(_: &str) -> Result<(String, String)> {
    Err(EngineError::State("loading .jsfl files from disk is not available in the browser; pass 'source'".into()))
}

// ----- Lexer ------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Ident(String),
    Num(f64),
    Str(String),
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Dot,
    Comma,
    Semi,
    Colon,
    Question,
    Assign,
    PlusAssign,
    MinusAssign,
    StarAssign,
    SlashAssign,
    PlusPlus,
    MinusMinus,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    EqEq,
    NotEq,
    Lt,
    Le,
    Gt,
    Ge,
    AndAnd,
    OrOr,
    Bang,
    Eof,
}

#[derive(Clone, Debug)]
struct SpannedTok {
    tok: Tok,
    line: usize,
}

fn lex(src: &str) -> std::result::Result<Vec<SpannedTok>, String> {
    let bytes = src.as_bytes();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut out = Vec::new();
    // Strip UTF-8 BOM if present
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        i = 3;
    }

    while i < bytes.len() {
        let b = bytes[i];
        match b {
            b'\n' => {
                line += 1;
                i += 1;
            }
            b' ' | b'\t' | b'\r' => i += 1,
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                let start_line = line;
                i += 2;
                let mut closed = false;
                while i + 1 < bytes.len() {
                    if bytes[i] == b'\n' {
                        line += 1;
                    }
                    if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                        i += 2;
                        closed = true;
                        break;
                    }
                    i += 1;
                }
                if !closed {
                    return Err(format!("JSFL line {start_line}: unterminated /* comment"));
                }
            }
            b'\'' | b'"' => {
                let quote = b as char;
                let start_line = line;
                i += 1;
                let rest = src.get(i..).unwrap_or("");
                let mut chars = rest.char_indices();
                let mut s = String::new();
                let mut end_rel = None;
                while let Some((rel, ch)) = chars.next() {
                    if ch == quote {
                        end_rel = Some(rel + ch.len_utf8());
                        break;
                    }
                    if ch == '\n' {
                        return Err(format!("JSFL line {start_line}: newline inside string literal"));
                    }
                    if ch == '\\' {
                        let Some((_, esc)) = chars.next() else {
                            return Err(format!("JSFL line {start_line}: trailing backslash in string"));
                        };
                        match esc {
                            'n' => s.push('\n'),
                            'r' => s.push('\r'),
                            't' => s.push('\t'),
                            '\\' => s.push('\\'),
                            '\'' => s.push('\''),
                            '"' => s.push('"'),
                            'x' => {
                                let mut hex = String::new();
                                for _ in 0..2 {
                                    if let Some((_, hc)) = chars.next() {
                                        hex.push(hc);
                                    }
                                }
                                let code = u8::from_str_radix(&hex, 16).map_err(|_| format!("JSFL line {start_line}: invalid \\x escape"))?;
                                s.push(code as char);
                            }
                            'u' => {
                                let mut hex = String::new();
                                for _ in 0..4 {
                                    if let Some((_, hc)) = chars.next() {
                                        hex.push(hc);
                                    }
                                }
                                let code = u32::from_str_radix(&hex, 16).map_err(|_| format!("JSFL line {start_line}: invalid \\u escape"))?;
                                if let Some(uc) = char::from_u32(code) {
                                    s.push(uc);
                                }
                            }
                            other => s.push(other),
                        }
                    } else {
                        s.push(ch);
                    }
                }
                let Some(adv) = end_rel else {
                    return Err(format!("JSFL line {start_line}: unterminated string literal"));
                };
                i += adv;
                out.push(SpannedTok { tok: Tok::Str(s), line: start_line });
            }
            b'0'..=b'9' | b'.' if b.is_ascii_digit() || bytes.get(i + 1).is_some_and(u8::is_ascii_digit) => {
                let start = i;
                if b == b'0' && matches!(bytes.get(i + 1), Some(b'x' | b'X')) {
                    i += 2;
                    let hex_start = i;
                    while i < bytes.len() && bytes[i].is_ascii_hexdigit() {
                        i += 1;
                    }
                    let hex_str = src.get(hex_start..i).unwrap_or("");
                    let val = u64::from_str_radix(hex_str, 16).map_err(|_| format!("JSFL line {line}: invalid hex literal"))?;
                    out.push(SpannedTok { tok: Tok::Num(val as f64), line });
                } else {
                    while i < bytes.len() && bytes[i].is_ascii_digit() {
                        i += 1;
                    }
                    if bytes.get(i) == Some(&b'.') {
                        i += 1;
                        while i < bytes.len() && bytes[i].is_ascii_digit() {
                            i += 1;
                        }
                    }
                    if matches!(bytes.get(i), Some(b'e' | b'E')) {
                        i += 1;
                        if matches!(bytes.get(i), Some(b'+' | b'-')) {
                            i += 1;
                        }
                        while i < bytes.len() && bytes[i].is_ascii_digit() {
                            i += 1;
                        }
                    }
                    let num_str = src.get(start..i).unwrap_or("");
                    let val: f64 = num_str.parse().map_err(|_| format!("JSFL line {line}: invalid number '{num_str}'"))?;
                    if !val.is_finite() {
                        return Err(format!("JSFL line {line}: non-finite number '{num_str}'"));
                    }
                    out.push(SpannedTok { tok: Tok::Num(val), line });
                }
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' | b'$' => {
                let start = i;
                i += 1;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'$') {
                    i += 1;
                }
                let ident = src.get(start..i).unwrap_or("").to_string();
                out.push(SpannedTok { tok: Tok::Ident(ident), line });
            }
            _ => {
                let (tok, len) = match (b, bytes.get(i + 1).copied(), bytes.get(i + 2).copied()) {
                    (b'=', Some(b'='), Some(b'=')) => (Tok::EqEq, 3),
                    (b'!', Some(b'='), Some(b'=')) => (Tok::NotEq, 3),
                    (b'=', Some(b'='), _) => (Tok::EqEq, 2),
                    (b'!', Some(b'='), _) => (Tok::NotEq, 2),
                    (b'<', Some(b'='), _) => (Tok::Le, 2),
                    (b'>', Some(b'='), _) => (Tok::Ge, 2),
                    (b'&', Some(b'&'), _) => (Tok::AndAnd, 2),
                    (b'|', Some(b'|'), _) => (Tok::OrOr, 2),
                    (b'+', Some(b'+'), _) => (Tok::PlusPlus, 2),
                    (b'-', Some(b'-'), _) => (Tok::MinusMinus, 2),
                    (b'+', Some(b'='), _) => (Tok::PlusAssign, 2),
                    (b'-', Some(b'='), _) => (Tok::MinusAssign, 2),
                    (b'*', Some(b'='), _) => (Tok::StarAssign, 2),
                    (b'/', Some(b'='), _) => (Tok::SlashAssign, 2),
                    (b'(', _, _) => (Tok::LParen, 1),
                    (b')', _, _) => (Tok::RParen, 1),
                    (b'{', _, _) => (Tok::LBrace, 1),
                    (b'}', _, _) => (Tok::RBrace, 1),
                    (b'[', _, _) => (Tok::LBracket, 1),
                    (b']', _, _) => (Tok::RBracket, 1),
                    (b'.', _, _) => (Tok::Dot, 1),
                    (b',', _, _) => (Tok::Comma, 1),
                    (b';', _, _) => (Tok::Semi, 1),
                    (b':', _, _) => (Tok::Colon, 1),
                    (b'?', _, _) => (Tok::Question, 1),
                    (b'=', _, _) => (Tok::Assign, 1),
                    (b'+', _, _) => (Tok::Plus, 1),
                    (b'-', _, _) => (Tok::Minus, 1),
                    (b'*', _, _) => (Tok::Star, 1),
                    (b'/', _, _) => (Tok::Slash, 1),
                    (b'%', _, _) => (Tok::Percent, 1),
                    (b'<', _, _) => (Tok::Lt, 1),
                    (b'>', _, _) => (Tok::Gt, 1),
                    (b'!', _, _) => (Tok::Bang, 1),
                    _ => {
                        let ch = src.get(i..).and_then(|s| s.chars().next()).unwrap_or('?');
                        return Err(format!("JSFL line {line}: unexpected character '{ch}'"));
                    }
                };
                i += len;
                out.push(SpannedTok { tok, line });
            }
        }
    }
    out.push(SpannedTok { tok: Tok::Eof, line });
    Ok(out)
}

// ----- AST & Parser -----------------------------------------------------------------------------

#[derive(Clone, Debug)]
enum Stmt {
    Block(Vec<Stmt>),
    VarDecl(Vec<(String, Option<Expr>)>),
    FnDecl { name: String, params: Vec<String>, body: Vec<Stmt> },
    If { cond: Expr, then_br: Box<Stmt>, else_br: Option<Box<Stmt>> },
    While { cond: Expr, body: Box<Stmt> },
    For { init: Option<Box<Stmt>>, cond: Option<Expr>, update: Option<Expr>, body: Box<Stmt> },
    Return(Option<Expr>),
    Expr(Expr),
    Empty,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AssignOp {
    Set,
    Add,
    Sub,
    Mul,
    Div,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UnOp {
    Neg,
    Pos,
    Not,
}

#[derive(Clone, Debug)]
enum Expr {
    Null,
    Undefined,
    Bool(bool),
    Num(f64),
    Str(String),
    Ident(String),
    Array(Vec<Expr>),
    Object(Vec<(String, Expr)>),
    Member { obj: Box<Expr>, prop: String },
    Index { obj: Box<Expr>, idx: Box<Expr> },
    Call { callee: Box<Expr>, args: Vec<Expr> },
    New { callee: Box<Expr>, args: Vec<Expr> },
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Ternary { cond: Box<Expr>, then_e: Box<Expr>, else_e: Box<Expr> },
    Assign { target: Box<Expr>, op: AssignOp, val: Box<Expr> },
    Step { target: Box<Expr>, delta: f64, post: bool },
}

struct Parser {
    tokens: Vec<SpannedTok>,
    pos: usize,
}

impl Parser {
    fn new(tokens: Vec<SpannedTok>) -> Self {
        Self { tokens, pos: 0 }
    }

    fn peek(&self) -> &Tok {
        self.tokens.get(self.pos).map_or(&Tok::Eof, |s| &s.tok)
    }

    fn line(&self) -> usize {
        self.tokens.get(self.pos).map_or(1, |s| s.line)
    }

    fn next_tok(&mut self) -> Tok {
        let t = self.peek().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        t
    }

    fn eat(&mut self, want: &Tok) -> bool {
        if self.peek() == want {
            self.next_tok();
            true
        } else {
            false
        }
    }

    fn eat_kw(&mut self, kw: &str) -> bool {
        if matches!(self.peek(), Tok::Ident(s) if s == kw) {
            self.next_tok();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, want: &Tok, desc: &str) -> std::result::Result<(), String> {
        if self.eat(want) { Ok(()) } else { Err(format!("JSFL line {}: expected {desc}, found {:?}", self.line(), self.peek())) }
    }

    fn expect_ident(&mut self) -> std::result::Result<String, String> {
        let ln = self.line();
        match self.next_tok() {
            Tok::Ident(s) => Ok(s),
            other => Err(format!("JSFL line {ln}: expected identifier, found {other:?}")),
        }
    }

    fn eat_optional_semi(&mut self) {
        let _ = self.eat(&Tok::Semi);
    }

    fn parse_program(&mut self) -> std::result::Result<Vec<Stmt>, String> {
        let mut stmts = Vec::new();
        while self.peek() != &Tok::Eof {
            stmts.push(self.parse_stmt(0)?);
        }
        Ok(stmts)
    }

    fn parse_stmt(&mut self, depth: usize) -> std::result::Result<Stmt, String> {
        if depth > 64 {
            return Err(format!("JSFL line {}: nesting depth exceeded", self.line()));
        }
        if self.eat(&Tok::Semi) {
            return Ok(Stmt::Empty);
        }
        if self.eat(&Tok::LBrace) {
            let mut body = Vec::new();
            while self.peek() != &Tok::RBrace && self.peek() != &Tok::Eof {
                body.push(self.parse_stmt(depth + 1)?);
            }
            self.expect(&Tok::RBrace, "'}'")?;
            return Ok(Stmt::Block(body));
        }
        if self.eat_kw("var") || self.eat_kw("let") || self.eat_kw("const") {
            let decls = self.parse_var_decls(depth + 1)?;
            self.eat_optional_semi();
            return Ok(Stmt::VarDecl(decls));
        }
        if self.eat_kw("function") {
            let name = self.expect_ident()?;
            self.expect(&Tok::LParen, "'('")?;
            let mut params = Vec::new();
            if !self.eat(&Tok::RParen) {
                loop {
                    params.push(self.expect_ident()?);
                    if !self.eat(&Tok::Comma) {
                        break;
                    }
                }
                self.expect(&Tok::RParen, "')'")?;
            }
            self.expect(&Tok::LBrace, "'{'")?;
            let mut body = Vec::new();
            while self.peek() != &Tok::RBrace && self.peek() != &Tok::Eof {
                body.push(self.parse_stmt(depth + 1)?);
            }
            self.expect(&Tok::RBrace, "'}'")?;
            return Ok(Stmt::FnDecl { name, params, body });
        }
        if self.eat_kw("if") {
            self.expect(&Tok::LParen, "'('")?;
            let cond = self.parse_expr(depth + 1)?;
            self.expect(&Tok::RParen, "')'")?;
            let then_br = Box::new(self.parse_stmt(depth + 1)?);
            let else_br = if self.eat_kw("else") { Some(Box::new(self.parse_stmt(depth + 1)?)) } else { None };
            return Ok(Stmt::If { cond, then_br, else_br });
        }
        if self.eat_kw("while") {
            self.expect(&Tok::LParen, "'('")?;
            let cond = self.parse_expr(depth + 1)?;
            self.expect(&Tok::RParen, "')'")?;
            let body = Box::new(self.parse_stmt(depth + 1)?);
            return Ok(Stmt::While { cond, body });
        }
        if self.eat_kw("for") {
            self.expect(&Tok::LParen, "'('")?;
            let init = if self.eat(&Tok::Semi) {
                None
            } else if self.eat_kw("var") || self.eat_kw("let") || self.eat_kw("const") {
                let decls = self.parse_var_decls(depth + 1)?;
                self.expect(&Tok::Semi, "';'")?;
                Some(Box::new(Stmt::VarDecl(decls)))
            } else {
                let e = self.parse_expr(depth + 1)?;
                self.expect(&Tok::Semi, "';'")?;
                Some(Box::new(Stmt::Expr(e)))
            };
            let cond = if self.eat(&Tok::Semi) {
                None
            } else {
                let c = self.parse_expr(depth + 1)?;
                self.expect(&Tok::Semi, "';'")?;
                Some(c)
            };
            let update = if self.eat(&Tok::RParen) {
                None
            } else {
                let u = self.parse_expr(depth + 1)?;
                self.expect(&Tok::RParen, "')'")?;
                Some(u)
            };
            let body = Box::new(self.parse_stmt(depth + 1)?);
            return Ok(Stmt::For { init, cond, update, body });
        }
        if self.eat_kw("return") {
            if self.eat(&Tok::Semi) || self.peek() == &Tok::RBrace || self.peek() == &Tok::Eof {
                return Ok(Stmt::Return(None));
            }
            let e = self.parse_expr(depth + 1)?;
            self.eat_optional_semi();
            return Ok(Stmt::Return(Some(e)));
        }
        let expr = self.parse_expr(depth + 1)?;
        self.eat_optional_semi();
        Ok(Stmt::Expr(expr))
    }

    fn parse_var_decls(&mut self, depth: usize) -> std::result::Result<Vec<(String, Option<Expr>)>, String> {
        let mut decls = Vec::new();
        loop {
            let name = self.expect_ident()?;
            let init = if self.eat(&Tok::Assign) { Some(self.parse_expr(depth + 1)?) } else { None };
            decls.push((name, init));
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        Ok(decls)
    }

    fn parse_expr(&mut self, depth: usize) -> std::result::Result<Expr, String> {
        if depth > 64 {
            return Err(format!("JSFL line {}: expression nesting depth exceeded", self.line()));
        }
        let lhs = self.parse_ternary(depth + 1)?;
        let op = match self.peek() {
            Tok::Assign => Some(AssignOp::Set),
            Tok::PlusAssign => Some(AssignOp::Add),
            Tok::MinusAssign => Some(AssignOp::Sub),
            Tok::StarAssign => Some(AssignOp::Mul),
            Tok::SlashAssign => Some(AssignOp::Div),
            _ => None,
        };
        if let Some(op) = op {
            self.next_tok();
            let rhs = self.parse_expr(depth + 1)?;
            return Ok(Expr::Assign { target: Box::new(lhs), op, val: Box::new(rhs) });
        }
        Ok(lhs)
    }

    fn parse_ternary(&mut self, depth: usize) -> std::result::Result<Expr, String> {
        let cond = self.parse_or(depth + 1)?;
        if self.eat(&Tok::Question) {
            let then_e = self.parse_expr(depth + 1)?;
            self.expect(&Tok::Colon, "':'")?;
            let else_e = self.parse_expr(depth + 1)?;
            return Ok(Expr::Ternary { cond: Box::new(cond), then_e: Box::new(then_e), else_e: Box::new(else_e) });
        }
        Ok(cond)
    }

    fn parse_or(&mut self, depth: usize) -> std::result::Result<Expr, String> {
        let mut left = self.parse_and(depth + 1)?;
        while self.eat(&Tok::OrOr) {
            let right = self.parse_and(depth + 1)?;
            left = Expr::Binary(BinOp::Or, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_and(&mut self, depth: usize) -> std::result::Result<Expr, String> {
        let mut left = self.parse_eq(depth + 1)?;
        while self.eat(&Tok::AndAnd) {
            let right = self.parse_eq(depth + 1)?;
            left = Expr::Binary(BinOp::And, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_eq(&mut self, depth: usize) -> std::result::Result<Expr, String> {
        let mut left = self.parse_cmp(depth + 1)?;
        loop {
            let op = match self.peek() {
                Tok::EqEq => BinOp::Eq,
                Tok::NotEq => BinOp::Ne,
                _ => break,
            };
            self.next_tok();
            let right = self.parse_cmp(depth + 1)?;
            left = Expr::Binary(op, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_cmp(&mut self, depth: usize) -> std::result::Result<Expr, String> {
        let mut left = self.parse_add(depth + 1)?;
        loop {
            let op = match self.peek() {
                Tok::Lt => BinOp::Lt,
                Tok::Le => BinOp::Le,
                Tok::Gt => BinOp::Gt,
                Tok::Ge => BinOp::Ge,
                _ => break,
            };
            self.next_tok();
            let right = self.parse_add(depth + 1)?;
            left = Expr::Binary(op, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_add(&mut self, depth: usize) -> std::result::Result<Expr, String> {
        let mut left = self.parse_mul(depth + 1)?;
        loop {
            let op = match self.peek() {
                Tok::Plus => BinOp::Add,
                Tok::Minus => BinOp::Sub,
                _ => break,
            };
            self.next_tok();
            let right = self.parse_mul(depth + 1)?;
            left = Expr::Binary(op, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_mul(&mut self, depth: usize) -> std::result::Result<Expr, String> {
        let mut left = self.parse_unary(depth + 1)?;
        loop {
            let op = match self.peek() {
                Tok::Star => BinOp::Mul,
                Tok::Slash => BinOp::Div,
                Tok::Percent => BinOp::Rem,
                _ => break,
            };
            self.next_tok();
            let right = self.parse_unary(depth + 1)?;
            left = Expr::Binary(op, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_unary(&mut self, depth: usize) -> std::result::Result<Expr, String> {
        if self.eat(&Tok::Minus) {
            return Ok(Expr::Unary(UnOp::Neg, Box::new(self.parse_unary(depth + 1)?)));
        }
        if self.eat(&Tok::Plus) {
            return Ok(Expr::Unary(UnOp::Pos, Box::new(self.parse_unary(depth + 1)?)));
        }
        if self.eat(&Tok::Bang) {
            return Ok(Expr::Unary(UnOp::Not, Box::new(self.parse_unary(depth + 1)?)));
        }
        if self.eat(&Tok::PlusPlus) {
            return Ok(Expr::Step { target: Box::new(self.parse_postfix(depth + 1)?), delta: 1.0, post: false });
        }
        if self.eat(&Tok::MinusMinus) {
            return Ok(Expr::Step { target: Box::new(self.parse_postfix(depth + 1)?), delta: -1.0, post: false });
        }
        if self.eat_kw("new") {
            let callee = self.parse_primary(depth + 1)?;
            let args = if self.eat(&Tok::LParen) { self.parse_arg_list(depth + 1)? } else { Vec::new() };
            return Ok(Expr::New { callee: Box::new(callee), args });
        }
        self.parse_postfix(depth + 1)
    }

    fn parse_postfix(&mut self, depth: usize) -> std::result::Result<Expr, String> {
        let mut expr = self.parse_primary(depth + 1)?;
        loop {
            if self.eat(&Tok::Dot) {
                let prop = self.expect_ident()?;
                expr = Expr::Member { obj: Box::new(expr), prop };
            } else if self.eat(&Tok::LBracket) {
                let idx = self.parse_expr(depth + 1)?;
                self.expect(&Tok::RBracket, "']'")?;
                expr = Expr::Index { obj: Box::new(expr), idx: Box::new(idx) };
            } else if self.eat(&Tok::LParen) {
                let args = self.parse_arg_list(depth + 1)?;
                expr = Expr::Call { callee: Box::new(expr), args };
            } else if self.eat(&Tok::PlusPlus) {
                expr = Expr::Step { target: Box::new(expr), delta: 1.0, post: true };
            } else if self.eat(&Tok::MinusMinus) {
                expr = Expr::Step { target: Box::new(expr), delta: -1.0, post: true };
            } else {
                break;
            }
        }
        Ok(expr)
    }

    fn parse_arg_list(&mut self, depth: usize) -> std::result::Result<Vec<Expr>, String> {
        let mut args = Vec::new();
        if self.eat(&Tok::RParen) {
            return Ok(args);
        }
        loop {
            args.push(self.parse_expr(depth + 1)?);
            if !self.eat(&Tok::Comma) {
                break;
            }
            if self.peek() == &Tok::RParen {
                break;
            }
        }
        self.expect(&Tok::RParen, "')'")?;
        Ok(args)
    }

    fn parse_primary(&mut self, depth: usize) -> std::result::Result<Expr, String> {
        let ln = self.line();
        match self.next_tok() {
            Tok::Num(n) => Ok(Expr::Num(n)),
            Tok::Str(s) => Ok(Expr::Str(s)),
            Tok::Ident(id) => match id.as_str() {
                "true" => Ok(Expr::Bool(true)),
                "false" => Ok(Expr::Bool(false)),
                "null" => Ok(Expr::Null),
                "undefined" => Ok(Expr::Undefined),
                _ => Ok(Expr::Ident(id)),
            },
            Tok::LParen => {
                let e = self.parse_expr(depth + 1)?;
                self.expect(&Tok::RParen, "')'")?;
                Ok(e)
            }
            Tok::LBracket => {
                let mut items = Vec::new();
                if !self.eat(&Tok::RBracket) {
                    loop {
                        items.push(self.parse_expr(depth + 1)?);
                        if !self.eat(&Tok::Comma) {
                            break;
                        }
                        if self.peek() == &Tok::RBracket {
                            break;
                        }
                    }
                    self.expect(&Tok::RBracket, "']'")?;
                }
                Ok(Expr::Array(items))
            }
            Tok::LBrace => {
                let mut fields = Vec::new();
                if !self.eat(&Tok::RBrace) {
                    loop {
                        let key = match self.next_tok() {
                            Tok::Ident(s) | Tok::Str(s) => s,
                            Tok::Num(n) => n.to_string(),
                            other => return Err(format!("JSFL line {ln}: expected object property key, found {other:?}")),
                        };
                        self.expect(&Tok::Colon, "':'")?;
                        let val = self.parse_expr(depth + 1)?;
                        fields.push((key, val));
                        if !self.eat(&Tok::Comma) {
                            break;
                        }
                        if self.peek() == &Tok::RBrace {
                            break;
                        }
                    }
                    self.expect(&Tok::RBrace, "'}'")?;
                }
                Ok(Expr::Object(fields))
            }
            other => Err(format!("JSFL line {ln}: unexpected token {other:?}")),
        }
    }
}

// ----- Runtime & Host DOM -----------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum JsVal {
    Undefined,
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Array(Vec<JsVal>),
    Object(BTreeMap<String, JsVal>),
    FlGlobal,
    OutputPanel,
    DocumentDom,
    TimelineDom,
    LayerDom(usize),
}

impl JsVal {
    fn truthy(&self) -> bool {
        match self {
            Self::Undefined | Self::Null => false,
            Self::Bool(b) => *b,
            Self::Num(n) => *n != 0.0 && !n.is_nan(),
            Self::Str(s) => !s.is_empty(),
            Self::Array(_) | Self::Object(_) | Self::FlGlobal | Self::OutputPanel | Self::DocumentDom | Self::TimelineDom | Self::LayerDom(_) => true,
        }
    }

    fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Num(n) if n.is_finite() => Some(*n),
            Self::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
            Self::Str(s) => s.trim().parse::<f64>().ok().filter(|n| n.is_finite()),
            _ => None,
        }
    }

    fn as_u32(&self) -> Option<u32> {
        let n = self.as_f64()?;
        if n < 0.0 || n > f64::from(u32::MAX) {
            return None;
        }
        Some(n.floor() as u32)
    }

    fn to_js_string(&self) -> String {
        match self {
            Self::Undefined => "undefined".into(),
            Self::Null => "null".into(),
            Self::Bool(b) => b.to_string(),
            Self::Num(n) => {
                if n.fract() == 0.0 && n.abs() < 1e15 {
                    format!("{}", *n as i64)
                } else {
                    n.to_string()
                }
            }
            Self::Str(s) => s.clone(),
            Self::Array(items) => items.iter().map(Self::to_js_string).collect::<Vec<_>>().join(","),
            Self::Object(_) => "[object Object]".into(),
            Self::FlGlobal => "[object Flash]".into(),
            Self::OutputPanel => "[object OutputPanel]".into(),
            Self::DocumentDom => "[object Document]".into(),
            Self::TimelineDom => "[object Timeline]".into(),
            Self::LayerDom(_) => "[object Layer]".into(),
        }
    }
}

#[derive(Clone, Debug)]
struct UserFn {
    params: Vec<String>,
    body: Vec<Stmt>,
}

enum Flow {
    Next,
    Return(JsVal),
}

struct JsflVm<'a> {
    s: &'a mut Session,
    globals: BTreeMap<String, JsVal>,
    scopes: Vec<BTreeMap<String, JsVal>>,
    funcs: BTreeMap<String, UserFn>,
    trace: Vec<String>,
    commands_executed: u32,
    steps: usize,
    selected_frames: Option<(u32, u32)>,
}

impl<'a> JsflVm<'a> {
    fn new(s: &'a mut Session) -> Self {
        let mut globals = BTreeMap::new();
        globals.insert("fl".into(), JsVal::FlGlobal);
        globals.insert("an".into(), JsVal::FlGlobal);
        Self { s, globals, scopes: Vec::new(), funcs: BTreeMap::new(), trace: Vec::new(), commands_executed: 0, steps: 0, selected_frames: None }
    }

    fn tick(&mut self) -> Result<()> {
        self.steps += 1;
        if self.steps > MAX_JSFL_STEPS {
            return Err(EngineError::State(format!("JSFL script exceeded the {MAX_JSFL_STEPS}-step execution budget")));
        }
        Ok(())
    }

    fn exec_cmd(&mut self, id: &str, params: &Value) -> Result<Value> {
        let out = self.s.execute_nested(id, params)?;
        self.commands_executed = self.commands_executed.saturating_add(1);
        Ok(out)
    }

    fn push_trace(&mut self, line: String) {
        if self.trace.len() < MAX_TRACE_LINES {
            let capped: String = line.chars().take(MAX_TRACE_CHARS).collect();
            self.trace.push(capped);
        }
    }

    fn get_var(&self, name: &str) -> JsVal {
        for scope in self.scopes.iter().rev() {
            if let Some(v) = scope.get(name) {
                return v.clone();
            }
        }
        self.globals.get(name).cloned().unwrap_or(JsVal::Undefined)
    }

    fn decl_var(&mut self, name: String, val: JsVal) {
        if let Some(top) = self.scopes.last_mut() {
            top.insert(name, val);
        } else {
            self.globals.insert(name, val);
        }
    }

    fn set_var(&mut self, name: &str, val: JsVal) {
        for scope in self.scopes.iter_mut().rev() {
            if let Some(slot) = scope.get_mut(name) {
                *slot = val;
                return;
            }
        }
        self.globals.insert(name.to_string(), val);
    }

    fn run_program(&mut self, stmts: &[Stmt]) -> Result<()> {
        for stmt in stmts {
            if let Stmt::FnDecl { name, params, body } = stmt {
                self.funcs.insert(name.clone(), UserFn { params: params.clone(), body: body.clone() });
            }
        }
        for stmt in stmts {
            if matches!(stmt, Stmt::FnDecl { .. }) {
                continue;
            }
            if let Flow::Return(_) = self.exec_stmt(stmt, 0)? {
                break;
            }
        }
        Ok(())
    }

    fn exec_stmt(&mut self, stmt: &Stmt, call_depth: usize) -> Result<Flow> {
        self.tick()?;
        match stmt {
            Stmt::Empty => Ok(Flow::Next),
            Stmt::FnDecl { name, params, body } => {
                self.funcs.insert(name.clone(), UserFn { params: params.clone(), body: body.clone() });
                Ok(Flow::Next)
            }
            Stmt::Block(list) => {
                for st in list {
                    if let Flow::Return(v) = self.exec_stmt(st, call_depth)? {
                        return Ok(Flow::Return(v));
                    }
                }
                Ok(Flow::Next)
            }
            Stmt::VarDecl(decls) => {
                for (name, init) in decls {
                    let v = match init {
                        Some(e) => self.eval_expr(e, call_depth)?,
                        None => JsVal::Undefined,
                    };
                    self.decl_var(name.clone(), v);
                }
                Ok(Flow::Next)
            }
            Stmt::If { cond, then_br, else_br } => {
                let c = self.eval_expr(cond, call_depth)?;
                if c.truthy() {
                    self.exec_stmt(then_br, call_depth)
                } else if let Some(eb) = else_br {
                    self.exec_stmt(eb, call_depth)
                } else {
                    Ok(Flow::Next)
                }
            }
            Stmt::While { cond, body } => {
                while self.eval_expr(cond, call_depth)?.truthy() {
                    if let Flow::Return(v) = self.exec_stmt(body, call_depth)? {
                        return Ok(Flow::Return(v));
                    }
                }
                Ok(Flow::Next)
            }
            Stmt::For { init, cond, update, body } => {
                if let Some(init_st) = init {
                    let _ = self.exec_stmt(init_st, call_depth)?;
                }
                loop {
                    if let Some(c) = cond
                        && !self.eval_expr(c, call_depth)?.truthy()
                    {
                        break;
                    }
                    if let Flow::Return(v) = self.exec_stmt(body, call_depth)? {
                        return Ok(Flow::Return(v));
                    }
                    if let Some(u) = update {
                        let _ = self.eval_expr(u, call_depth)?;
                    }
                }
                Ok(Flow::Next)
            }
            Stmt::Return(opt_e) => {
                let v = match opt_e {
                    Some(e) => self.eval_expr(e, call_depth)?,
                    None => JsVal::Undefined,
                };
                Ok(Flow::Return(v))
            }
            Stmt::Expr(e) => {
                let _ = self.eval_expr(e, call_depth)?;
                Ok(Flow::Next)
            }
        }
    }

    fn eval_expr(&mut self, expr: &Expr, call_depth: usize) -> Result<JsVal> {
        self.tick()?;
        match expr {
            Expr::Null => Ok(JsVal::Null),
            Expr::Undefined => Ok(JsVal::Undefined),
            Expr::Bool(b) => Ok(JsVal::Bool(*b)),
            Expr::Num(n) => Ok(JsVal::Num(*n)),
            Expr::Str(s) => Ok(JsVal::Str(s.clone())),
            Expr::Ident(name) => Ok(self.get_var(name)),
            Expr::Array(items) => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    out.push(self.eval_expr(item, call_depth)?);
                }
                Ok(JsVal::Array(out))
            }
            Expr::Object(fields) => {
                let mut map = BTreeMap::new();
                for (k, v) in fields {
                    map.insert(k.clone(), self.eval_expr(v, call_depth)?);
                }
                Ok(JsVal::Object(map))
            }
            Expr::Unary(op, inner) => {
                let v = self.eval_expr(inner, call_depth)?;
                match op {
                    UnOp::Neg => Ok(JsVal::Num(-v.as_f64().unwrap_or(0.0))),
                    UnOp::Pos => Ok(JsVal::Num(v.as_f64().unwrap_or(0.0))),
                    UnOp::Not => Ok(JsVal::Bool(!v.truthy())),
                }
            }
            Expr::Binary(op, lhs_e, rhs_e) => {
                if *op == BinOp::And {
                    let l = self.eval_expr(lhs_e, call_depth)?;
                    return if !l.truthy() { Ok(l) } else { self.eval_expr(rhs_e, call_depth) };
                }
                if *op == BinOp::Or {
                    let l = self.eval_expr(lhs_e, call_depth)?;
                    return if l.truthy() { Ok(l) } else { self.eval_expr(rhs_e, call_depth) };
                }
                let l = self.eval_expr(lhs_e, call_depth)?;
                let r = self.eval_expr(rhs_e, call_depth)?;
                Ok(eval_binary(*op, l, r))
            }
            Expr::Ternary { cond, then_e, else_e } => {
                let c = self.eval_expr(cond, call_depth)?;
                if c.truthy() { self.eval_expr(then_e, call_depth) } else { self.eval_expr(else_e, call_depth) }
            }
            Expr::Member { obj, prop } => {
                let base = self.eval_expr(obj, call_depth)?;
                self.read_property(&base, prop)
            }
            Expr::Index { obj, idx } => {
                let base = self.eval_expr(obj, call_depth)?;
                let key = self.eval_expr(idx, call_depth)?;
                self.read_index(&base, &key)
            }
            Expr::Assign { target, op, val } => {
                let rhs = self.eval_expr(val, call_depth)?;
                self.assign_target(target, *op, rhs, call_depth)
            }
            Expr::Step { target, delta, post } => {
                let old = self.eval_expr(target, call_depth)?;
                let old_num = old.as_f64().unwrap_or(0.0);
                let new_val = JsVal::Num(old_num + *delta);
                let _ = self.assign_target(target, AssignOp::Set, new_val.clone(), call_depth)?;
                Ok(if *post { JsVal::Num(old_num) } else { new_val })
            }
            Expr::New { callee, args } => {
                let mut arg_vals = Vec::with_capacity(args.len());
                for a in args {
                    arg_vals.push(self.eval_expr(a, call_depth)?);
                }
                if let Expr::Ident(name) = &**callee {
                    match name.as_str() {
                        "Array" => return Ok(JsVal::Array(arg_vals)),
                        "Object" => return Ok(JsVal::Object(BTreeMap::new())),
                        _ => {}
                    }
                }
                Ok(JsVal::Object(BTreeMap::new()))
            }
            Expr::Call { callee, args } => {
                let mut arg_vals = Vec::with_capacity(args.len());
                for a in args {
                    arg_vals.push(self.eval_expr(a, call_depth)?);
                }
                match &**callee {
                    Expr::Member { obj, prop } => {
                        if prop == "push"
                            && let Expr::Ident(var_name) = &**obj
                            && let JsVal::Array(mut arr) = self.get_var(var_name)
                        {
                            arr.extend_from_slice(&arg_vals);
                            let len = arr.len() as f64;
                            self.set_var(var_name, JsVal::Array(arr));
                            return Ok(JsVal::Num(len));
                        }
                        let recv = self.eval_expr(obj, call_depth)?;
                        self.call_method(recv, prop, &arg_vals)
                    }
                    Expr::Ident(fn_name) => self.call_function(fn_name, &arg_vals, call_depth),
                    _ => Err(EngineError::Param("JSFL: unsupported call target".into())),
                }
            }
        }
    }

    fn assign_target(&mut self, target: &Expr, op: AssignOp, rhs: JsVal, call_depth: usize) -> Result<JsVal> {
        let combine = |cur: JsVal, op: AssignOp, rhs: JsVal| -> JsVal {
            match op {
                AssignOp::Set => rhs,
                AssignOp::Add => eval_binary(BinOp::Add, cur, rhs),
                AssignOp::Sub => eval_binary(BinOp::Sub, cur, rhs),
                AssignOp::Mul => eval_binary(BinOp::Mul, cur, rhs),
                AssignOp::Div => eval_binary(BinOp::Div, cur, rhs),
            }
        };
        match target {
            Expr::Ident(name) => {
                let next = if op == AssignOp::Set { rhs } else { combine(self.get_var(name), op, rhs) };
                self.set_var(name, next.clone());
                Ok(next)
            }
            Expr::Member { obj, prop } => {
                if let Expr::Ident(var_name) = &**obj
                    && let JsVal::Object(mut map) = self.get_var(var_name)
                {
                    let cur = map.get(prop).cloned().unwrap_or(JsVal::Undefined);
                    let next = combine(cur, op, rhs);
                    map.insert(prop.clone(), next.clone());
                    self.set_var(var_name, JsVal::Object(map));
                    return Ok(next);
                }
                let base = self.eval_expr(obj, call_depth)?;
                let next = if op == AssignOp::Set { rhs } else { combine(self.read_property(&base, prop)?, op, rhs) };
                self.write_host_property(&base, prop, &next)?;
                Ok(next)
            }
            Expr::Index { obj, idx } => {
                let k = self.eval_expr(idx, call_depth)?;
                if let Expr::Ident(var_name) = &**obj {
                    match self.get_var(var_name) {
                        JsVal::Array(mut arr) => {
                            if let Some(pos) = k.as_u32().map(|u| u as usize) {
                                if pos >= arr.len() && pos < 10_000 {
                                    arr.resize(pos + 1, JsVal::Undefined);
                                }
                                if let Some(slot) = arr.get_mut(pos) {
                                    let next = combine(slot.clone(), op, rhs);
                                    *slot = next.clone();
                                    self.set_var(var_name, JsVal::Array(arr));
                                    return Ok(next);
                                }
                            }
                        }
                        JsVal::Object(mut map) => {
                            let key = k.to_js_string();
                            let cur = map.get(&key).cloned().unwrap_or(JsVal::Undefined);
                            let next = combine(cur, op, rhs);
                            map.insert(key, next.clone());
                            self.set_var(var_name, JsVal::Object(map));
                            return Ok(next);
                        }
                        _ => {}
                    }
                }
                Ok(rhs)
            }
            _ => Err(EngineError::Param("JSFL: invalid assignment left-hand side".into())),
        }
    }

    fn call_function(&mut self, name: &str, args: &[JsVal], call_depth: usize) -> Result<JsVal> {
        match name {
            "parseInt" => {
                let s = args.first().map(JsVal::to_js_string).unwrap_or_default();
                let radix = args.get(1).and_then(JsVal::as_u32).unwrap_or(10).clamp(2, 36);
                let trimmed = s.trim();
                let val = if let Some(hex) = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X")) {
                    i64::from_str_radix(hex, 16).unwrap_or(0) as f64
                } else {
                    i64::from_str_radix(trimmed, radix).map(|v| v as f64).unwrap_or_else(|_| trimmed.parse::<f64>().map_or(0.0, f64::trunc))
                };
                return Ok(JsVal::Num(val));
            }
            "parseFloat" | "Number" => {
                return Ok(JsVal::Num(args.first().and_then(JsVal::as_f64).unwrap_or(0.0)));
            }
            "String" => {
                return Ok(JsVal::Str(args.first().map(JsVal::to_js_string).unwrap_or_default()));
            }
            "Boolean" => {
                return Ok(JsVal::Bool(args.first().is_some_and(JsVal::truthy)));
            }
            _ => {}
        }
        if call_depth >= MAX_CALL_DEPTH {
            return Err(EngineError::State("JSFL maximum function call depth exceeded".into()));
        }
        let Some(func) = self.funcs.get(name).cloned() else {
            return Err(EngineError::Param(format!("JSFL: unknown function '{name}'")));
        };
        let mut frame = BTreeMap::new();
        for (idx, param) in func.params.iter().enumerate() {
            frame.insert(param.clone(), args.get(idx).cloned().unwrap_or(JsVal::Undefined));
        }
        self.scopes.push(frame);
        let mut ret = JsVal::Undefined;
        for st in &func.body {
            if let Flow::Return(v) = self.exec_stmt(st, call_depth + 1)? {
                ret = v;
                break;
            }
        }
        self.scopes.pop();
        Ok(ret)
    }

    fn read_index(&self, base: &JsVal, key: &JsVal) -> Result<JsVal> {
        match base {
            JsVal::Array(items) => Ok(key.as_u32().and_then(|i| items.get(i as usize)).cloned().unwrap_or(JsVal::Undefined)),
            JsVal::Object(map) => Ok(map.get(&key.to_js_string()).cloned().unwrap_or(JsVal::Undefined)),
            JsVal::Str(s) => Ok(key.as_u32().and_then(|i| s.chars().nth(i as usize)).map_or(JsVal::Undefined, |c| JsVal::Str(c.to_string()))),
            _ => self.read_property(base, &key.to_js_string()),
        }
    }

    fn read_property(&self, base: &JsVal, prop: &str) -> Result<JsVal> {
        match base {
            JsVal::Array(items) if prop == "length" => Ok(JsVal::Num(items.len() as f64)),
            JsVal::Str(s) if prop == "length" => Ok(JsVal::Num(s.chars().count() as f64)),
            JsVal::Object(map) => Ok(map.get(prop).cloned().unwrap_or(JsVal::Undefined)),
            JsVal::FlGlobal => match prop {
                "outputPanel" => Ok(JsVal::OutputPanel),
                "documents" => Ok(JsVal::Array(vec![JsVal::DocumentDom])),
                _ => Ok(JsVal::Undefined),
            },
            JsVal::DocumentDom => match prop {
                "width" => Ok(JsVal::Num(f64::from(self.s.doc.stage.width))),
                "height" => Ok(JsVal::Num(f64::from(self.s.doc.stage.height))),
                "frameRate" => Ok(JsVal::Num(f64::from(self.s.doc.stage.fps))),
                "backgroundColor" => Ok(JsVal::Str(self.s.doc.stage.background.to_hex())),
                "currentTimeline" => Ok(JsVal::Num(self.s.scene as f64)),
                "timelines" => Ok(JsVal::Array(vec![JsVal::TimelineDom; self.s.doc.scenes.len()])),
                "selection" => {
                    let ids: Vec<JsVal> = self
                        .s
                        .selection
                        .id_list()
                        .into_iter()
                        .map(|id| {
                            let mut m = BTreeMap::new();
                            m.insert("id".into(), JsVal::Num(id as f64));
                            JsVal::Object(m)
                        })
                        .collect();
                    Ok(JsVal::Array(ids))
                }
                "name" => {
                    Ok(JsVal::Str(self.s.path.as_ref().and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or("Untitled-1").to_string()))
                }
                _ => Ok(JsVal::Undefined),
            },
            JsVal::TimelineDom => match prop {
                "name" => Ok(JsVal::Str(self.s.doc.scenes.get(self.s.scene).map_or("Scene 1", |sc| sc.name.as_str()).to_string())),
                "currentFrame" => Ok(JsVal::Num(f64::from(self.s.frame))),
                "currentLayer" => Ok(JsVal::Num(self.s.active_layer_index().unwrap_or(0) as f64)),
                "frameCount" => Ok(JsVal::Num(f64::from(self.s.frame_count()))),
                "layerCount" => Ok(JsVal::Num(self.s.timeline().layers.len() as f64)),
                "layers" => {
                    let n = self.s.timeline().layers.len();
                    Ok(JsVal::Array((0..n).map(JsVal::LayerDom).collect()))
                }
                _ => Ok(JsVal::Undefined),
            },
            JsVal::LayerDom(idx) => {
                let Some(layer) = self.s.timeline().layers.get(*idx) else { return Ok(JsVal::Undefined) };
                match prop {
                    "name" => Ok(JsVal::Str(layer.name.clone())),
                    "visible" => Ok(JsVal::Bool(layer.visible)),
                    "locked" => Ok(JsVal::Bool(layer.locked)),
                    "outline" => Ok(JsVal::Bool(layer.outline)),
                    "frameCount" => Ok(JsVal::Num(f64::from(layer.keyframes.last().map_or(0, |k| k.start.saturating_add(k.duration))))),
                    "layerType" => {
                        let kind = match layer.kind {
                            LayerKind::Normal
                                if layer.parent.is_some_and(|pid| self.s.timeline().layer(pid).is_some_and(|pl| pl.kind == LayerKind::Mask)) =>
                            {
                                "masked"
                            }
                            LayerKind::Normal => "normal",
                            LayerKind::Guide => "guide",
                            LayerKind::Mask => "mask",
                            LayerKind::Folder => "folder",
                            LayerKind::Camera => "camera",
                            LayerKind::Armature => "armature",
                        };
                        Ok(JsVal::Str(kind.into()))
                    }
                    _ => Ok(JsVal::Undefined),
                }
            }
            _ => Ok(JsVal::Undefined),
        }
    }

    fn write_host_property(&mut self, base: &JsVal, prop: &str, val: &JsVal) -> Result<()> {
        match base {
            JsVal::DocumentDom => self.set_document_property(prop, val),
            JsVal::TimelineDom => match prop {
                "currentFrame" => {
                    let f = val.as_u32().ok_or_else(|| EngineError::Param("JSFL timeline.currentFrame must be a non-negative integer".into()))?;
                    self.selected_frames = Some((f, f + 1));
                    let _ = self.exec_cmd("timeline.goto", &json!({ "frame": f }))?;
                    Ok(())
                }
                "currentLayer" => {
                    let idx = val.as_u32().ok_or_else(|| EngineError::Param("JSFL timeline.currentLayer must be a non-negative integer".into()))?;
                    let _ = self.exec_cmd("layer.select", &json!({ "index": idx }))?;
                    Ok(())
                }
                "name" => {
                    let _ = self.exec_cmd("scene.rename", &json!({ "name": val.to_js_string() }))?;
                    Ok(())
                }
                _ => Ok(()),
            },
            JsVal::LayerDom(idx) => {
                let Some(layer_id) = self.s.timeline().layers.get(*idx).map(|l| l.id.0) else { return Ok(()) };
                self.apply_layer_property(Some(layer_id), prop, val)
            }
            _ => Ok(()),
        }
    }

    fn set_document_property(&mut self, prop: &str, val: &JsVal) -> Result<()> {
        match prop {
            "width" => {
                let w = val.as_u32().ok_or_else(|| EngineError::Param("JSFL document width must be a positive integer".into()))?;
                let _ = self.exec_cmd("doc.set_stage", &json!({ "width": w }))?;
            }
            "height" => {
                let h = val.as_u32().ok_or_else(|| EngineError::Param("JSFL document height must be a positive integer".into()))?;
                let _ = self.exec_cmd("doc.set_stage", &json!({ "height": h }))?;
            }
            "frameRate" | "fps" => {
                let fps = val.as_f64().ok_or_else(|| EngineError::Param("JSFL document frameRate must be a number".into()))?;
                let _ = self.exec_cmd("doc.set_stage", &json!({ "fps": fps }))?;
            }
            "backgroundColor" => {
                let hex = normalize_jsfl_color(val).ok_or_else(|| EngineError::Param("JSFL backgroundColor must be '#rrggbb' or 0xRRGGBB".into()))?;
                let _ = self.exec_cmd("doc.set_stage", &json!({ "background": hex }))?;
            }
            "currentTimeline" => {
                let idx = val.as_u32().ok_or_else(|| EngineError::Param("JSFL currentTimeline must be a scene index".into()))?;
                let _ = self.exec_cmd("scene.select", &json!({ "scene": idx }))?;
            }
            other => return Err(EngineError::Param(format!("JSFL: unsupported document property '{other}'"))),
        }
        Ok(())
    }

    fn apply_layer_property(&mut self, layer_id: Option<u64>, prop: &str, val: &JsVal) -> Result<()> {
        let target_id = layer_id.unwrap_or(self.s.layer.0);
        match prop {
            "name" => {
                let _ = self.exec_cmd("layer.rename", &json!({ "layer": target_id, "name": val.to_js_string() }))?;
            }
            "visible" => {
                let want = val.truthy();
                let cur = self.s.timeline().layers.iter().find(|l| l.id.0 == target_id).is_none_or(|l| l.visible);
                if cur != want {
                    let _ = self.exec_cmd("layer.toggle_visible", &json!({ "layer": target_id }))?;
                }
            }
            "locked" => {
                let want = val.truthy();
                let cur = self.s.timeline().layers.iter().find(|l| l.id.0 == target_id).is_some_and(|l| l.locked);
                if cur != want {
                    let _ = self.exec_cmd("layer.toggle_lock", &json!({ "layer": target_id }))?;
                }
            }
            "outline" => {
                let want = val.truthy();
                let cur = self.s.timeline().layers.iter().find(|l| l.id.0 == target_id).is_some_and(|l| l.outline);
                if cur != want {
                    let _ = self.exec_cmd("layer.toggle_outline", &json!({ "layer": target_id }))?;
                }
            }
            "layerType" => {
                let ty = map_jsfl_layer_type(&val.to_js_string());
                let _ = self.exec_cmd("layer.set_type", &json!({ "layer": target_id, "type": ty }))?;
            }
            _ => {}
        }
        Ok(())
    }

    fn call_method(&mut self, recv: JsVal, method: &str, args: &[JsVal]) -> Result<JsVal> {
        match recv {
            JsVal::FlGlobal => match method {
                "getDocumentDOM" => Ok(JsVal::DocumentDom),
                "trace" => {
                    let msg = args.iter().map(JsVal::to_js_string).collect::<Vec<_>>().join(" ");
                    self.push_trace(msg);
                    Ok(JsVal::Undefined)
                }
                _ => Err(EngineError::Param(format!("JSFL: unknown fl.{method}() method"))),
            },
            JsVal::OutputPanel => match method {
                "trace" => {
                    let msg = args.iter().map(JsVal::to_js_string).collect::<Vec<_>>().join(" ");
                    self.push_trace(msg);
                    Ok(JsVal::Undefined)
                }
                "clear" => {
                    self.trace.clear();
                    Ok(JsVal::Undefined)
                }
                _ => Err(EngineError::Param(format!("JSFL: unknown outputPanel.{method}() method"))),
            },
            JsVal::Array(mut items) => match method {
                "join" => {
                    let sep = args.first().map_or(",".to_string(), JsVal::to_js_string);
                    Ok(JsVal::Str(items.iter().map(JsVal::to_js_string).collect::<Vec<_>>().join(&sep)))
                }
                "push" => {
                    items.extend_from_slice(args);
                    Ok(JsVal::Num(items.len() as f64))
                }
                _ => Ok(JsVal::Undefined),
            },
            JsVal::Str(s) => match method {
                "toLowerCase" => Ok(JsVal::Str(s.to_lowercase())),
                "toUpperCase" => Ok(JsVal::Str(s.to_uppercase())),
                "trim" => Ok(JsVal::Str(s.trim().to_string())),
                _ => Ok(JsVal::Undefined),
            },
            JsVal::DocumentDom => self.call_doc_method(method, args),
            JsVal::TimelineDom => self.call_timeline_method(method, args),
            _ => Err(EngineError::Param(format!("JSFL: cannot call .{method}() on {}", recv.to_js_string()))),
        }
    }

    fn call_doc_method(&mut self, method: &str, args: &[JsVal]) -> Result<JsVal> {
        match method {
            "getTimeline" => Ok(JsVal::TimelineDom),
            "addNewScene" => {
                let mut params = json!({});
                if let Some(name) = args.first().filter(|v| !matches!(v, JsVal::Undefined | JsVal::Null)) {
                    params["name"] = json!(name.to_js_string());
                }
                let _ = self.exec_cmd("scene.new", &params)?;
                self.selected_frames = None;
                Ok(JsVal::Bool(true))
            }
            "deleteScene" => {
                if self.s.doc.scenes.len() <= 1 {
                    return Ok(JsVal::Bool(false));
                }
                let _ = self.exec_cmd("scene.delete", &json!({}))?;
                self.selected_frames = None;
                Ok(JsVal::Bool(true))
            }
            "renameScene" => {
                let name = args.first().map(JsVal::to_js_string).unwrap_or_default();
                let _ = self.exec_cmd("scene.rename", &json!({ "name": name }))?;
                Ok(JsVal::Bool(true))
            }
            "duplicateScene" => {
                let _ = self.exec_cmd("scene.duplicate", &json!({}))?;
                self.selected_frames = None;
                Ok(JsVal::Bool(true))
            }
            "editScene" => {
                let idx = args.first().and_then(JsVal::as_u32).unwrap_or(0);
                let _ = self.exec_cmd("scene.select", &json!({ "scene": idx }))?;
                self.selected_frames = None;
                Ok(JsVal::Undefined)
            }
            "selectAll" => {
                let _ = self.exec_cmd("edit.select_all", &json!({}))?;
                Ok(JsVal::Undefined)
            }
            "selectNone" => {
                let _ = self.exec_cmd("edit.deselect", &json!({}))?;
                Ok(JsVal::Undefined)
            }
            "deleteSelection" => {
                if !self.s.selection.is_empty() {
                    let _ = self.exec_cmd("edit.delete", &json!({}))?;
                }
                Ok(JsVal::Undefined)
            }
            "setDocumentProperty" => {
                let prop = args.first().map(JsVal::to_js_string).unwrap_or_default();
                let val = args.get(1).cloned().unwrap_or(JsVal::Undefined);
                self.set_document_property(&prop, &val)?;
                Ok(JsVal::Undefined)
            }
            "getDocumentProperty" => {
                let prop = args.first().map(JsVal::to_js_string).unwrap_or_default();
                let mapped = if prop == "fps" { "frameRate" } else { prop.as_str() };
                self.read_property(&JsVal::DocumentDom, mapped)
            }
            "addNewRectangle" => {
                let (left, top, right, bottom) = extract_jsfl_rect(args.first())?;
                let mut params = json!({ "x": left, "y": top, "w": (right - left).max(1.0), "h": (bottom - top).max(1.0), "object": true });
                if let Some(r) = args.get(1).and_then(JsVal::as_f64) {
                    params["radius"] = json!(r.max(0.0));
                }
                let res = self.exec_cmd("draw.rect", &params)?;
                if let Some(eid) = res.get("element").and_then(Value::as_u64) {
                    let _ = self.exec_cmd("element.select", &json!({ "ids": [eid] }))?;
                }
                Ok(JsVal::Undefined)
            }
            "addNewOval" => {
                let (left, top, right, bottom) = extract_jsfl_rect(args.first())?;
                let params = json!({ "x": left, "y": top, "w": (right - left).max(1.0), "h": (bottom - top).max(1.0), "object": true });
                let res = self.exec_cmd("draw.ellipse", &params)?;
                if let Some(eid) = res.get("element").and_then(Value::as_u64) {
                    let _ = self.exec_cmd("element.select", &json!({ "ids": [eid] }))?;
                }
                Ok(JsVal::Undefined)
            }
            "addNewLine" => {
                let (x0, y0) = extract_jsfl_point(args.first())?;
                let (x1, y1) = extract_jsfl_point(args.get(1))?;
                let _ = self.exec_cmd("draw.line", &json!({ "x0": x0, "y0": y0, "x1": x1, "y1": y1, "object": true }))?;
                Ok(JsVal::Undefined)
            }
            "moveSelectionBy" => {
                let (dx, dy) = extract_jsfl_point(args.first())?;
                let _ = self.exec_cmd("element.translate", &json!({ "dx": dx, "dy": dy }))?;
                Ok(JsVal::Undefined)
            }
            other => Err(EngineError::Param(format!("JSFL: unsupported Document method '{other}'"))),
        }
    }

    fn call_timeline_method(&mut self, method: &str, args: &[JsVal]) -> Result<JsVal> {
        match method {
            "addNewLayer" => {
                let name_opt = args.first().filter(|v| !matches!(v, JsVal::Undefined | JsVal::Null)).map(JsVal::to_js_string);
                let layer_type = args.get(1).filter(|v| !matches!(v, JsVal::Undefined | JsVal::Null)).map(|v| v.to_js_string().to_lowercase());
                let add_above = args.get(2).is_none_or(JsVal::truthy);

                let mut params = json!({});
                if let Some(n) = &name_opt {
                    params["name"] = json!(n);
                }
                if layer_type.as_deref() == Some("folder") {
                    let _ = self.exec_cmd("layer.new_folder", &params)?;
                } else {
                    let _ = self.exec_cmd("layer.new", &params)?;
                    if let Some(lt) = layer_type.as_deref()
                        && lt != "normal"
                    {
                        let mapped = map_jsfl_layer_type(lt);
                        let _ = self.exec_cmd("layer.set_type", &json!({ "type": mapped }))?;
                    }
                }
                if !add_above && self.s.timeline().layers.len() > 1 {
                    let _ = self.exec_cmd("layer.move_down", &json!({}))?;
                }
                Ok(JsVal::Num(self.s.active_layer_index().unwrap_or(0) as f64))
            }
            "deleteLayer" => {
                if let Some(idx) = args.first().and_then(JsVal::as_u32) {
                    let _ = self.exec_cmd("layer.select", &json!({ "index": idx }))?;
                }
                let _ = self.exec_cmd("layer.delete", &json!({}))?;
                Ok(JsVal::Undefined)
            }
            "setSelectedLayers" => {
                let idx = args.first().and_then(JsVal::as_u32).unwrap_or(0);
                let _ = self.exec_cmd("layer.select", &json!({ "index": idx }))?;
                Ok(JsVal::Undefined)
            }
            "setSelectedFrames" => {
                if let Some(JsVal::Array(triples)) = args.first() {
                    if let Some(layer_idx) = triples.first().and_then(JsVal::as_u32) {
                        let _ = self.exec_cmd("layer.select", &json!({ "index": layer_idx }))?;
                    }
                    let start = triples.get(1).and_then(JsVal::as_u32).unwrap_or(self.s.frame);
                    let end = triples.get(2).and_then(JsVal::as_u32).unwrap_or(start + 1).max(start + 1);
                    self.selected_frames = Some((start, end));
                    let _ = self.exec_cmd("timeline.goto", &json!({ "frame": start }))?;
                } else {
                    let start = args.first().and_then(JsVal::as_u32).unwrap_or(self.s.frame);
                    let end = args.get(1).and_then(JsVal::as_u32).unwrap_or(start + 1).max(start + 1);
                    self.selected_frames = Some((start, end));
                    let _ = self.exec_cmd("timeline.goto", &json!({ "frame": start }))?;
                }
                Ok(JsVal::Undefined)
            }
            "setLayerProperty" => {
                let prop = args.first().map(JsVal::to_js_string).unwrap_or_default();
                let val = args.get(1).cloned().unwrap_or(JsVal::Undefined);
                self.apply_layer_property(None, &prop, &val)?;
                Ok(JsVal::Undefined)
            }
            "insertFrames" => {
                let count = args.first().and_then(JsVal::as_u32).unwrap_or(1).max(1);
                let all_layers = args.get(1).is_some_and(JsVal::truthy);
                let frame = args.get(2).and_then(JsVal::as_u32).or_else(|| self.selected_frames.map(|(st, _)| st)).unwrap_or(self.s.frame);
                let _ = self.exec_cmd("timeline.insert_frame", &json!({ "count": count, "all_layers": all_layers, "frame": frame }))?;
                Ok(JsVal::Bool(true))
            }
            "removeFrames" => {
                let (start, end) = self.frame_span_args(args);
                let count = end.saturating_sub(start).max(1);
                let _ = self.exec_cmd("timeline.remove_frame", &json!({ "frame": start, "count": count }))?;
                Ok(JsVal::Undefined)
            }
            "insertKeyframe" => {
                let frame = args.first().and_then(JsVal::as_u32).or_else(|| self.selected_frames.map(|(st, _)| st)).unwrap_or(self.s.frame);
                let _ = self.exec_cmd("timeline.insert_keyframe", &json!({ "frame": frame }))?;
                let _ = self.exec_cmd("timeline.goto", &json!({ "frame": frame }))?;
                Ok(JsVal::Bool(true))
            }
            "convertToKeyframes" => {
                let (start, end_excl) = self.convert_span_args(args);
                let count = end_excl.saturating_sub(start).clamp(1, 256);
                for offset in 0..count {
                    let f = start + offset;
                    let _ = self.exec_cmd("timeline.insert_keyframe", &json!({ "frame": f }))?;
                }
                Ok(JsVal::Bool(true))
            }
            "insertBlankKeyframe" => {
                let frame = args.first().and_then(JsVal::as_u32).or_else(|| self.selected_frames.map(|(st, _)| st)).unwrap_or(self.s.frame);
                let _ = self.exec_cmd("timeline.insert_blank_keyframe", &json!({ "frame": frame }))?;
                let _ = self.exec_cmd("timeline.goto", &json!({ "frame": frame }))?;
                Ok(JsVal::Bool(true))
            }
            "convertToBlankKeyframes" => {
                let (start, end_excl) = self.convert_span_args(args);
                let count = end_excl.saturating_sub(start).clamp(1, 256);
                for offset in 0..count {
                    let f = start + offset;
                    let _ = self.exec_cmd("timeline.insert_blank_keyframe", &json!({ "frame": f }))?;
                }
                Ok(JsVal::Bool(true))
            }
            "clearKeyframes" => {
                let (start, end_excl) = self.convert_span_args(args);
                let count = end_excl.saturating_sub(start).max(1);
                let _ = self.exec_cmd("timeline.clear_keyframe", &json!({ "frame": start, "count": count }))?;
                Ok(JsVal::Undefined)
            }
            "createMotionTween" => {
                let frame = args.first().and_then(JsVal::as_u32).or_else(|| self.selected_frames.map(|(st, _)| st)).unwrap_or(self.s.frame);
                let _ = self.exec_cmd("timeline.create_tween", &json!({ "frame": frame }))?;
                Ok(JsVal::Undefined)
            }
            other => Err(EngineError::Param(format!("JSFL: unsupported Timeline method '{other}'"))),
        }
    }

    fn frame_span_args(&self, args: &[JsVal]) -> (u32, u32) {
        if let Some(st) = args.first().and_then(JsVal::as_u32) {
            let end = args.get(1).and_then(JsVal::as_u32).unwrap_or(st + 1).max(st + 1);
            (st, end)
        } else if let Some((st, end)) = self.selected_frames {
            (st, end.max(st + 1))
        } else {
            (self.s.frame, self.s.frame + 1)
        }
    }

    /// JSFL `clearKeyframes(startFrameIndex, [endFrameIndex])` & `convertToKeyframes(start, [end])`:
    /// in Animate JSFL, when `endFrameIndex` is explicitly passed it is an inclusive frame index
    /// (`clearKeyframes(4, 4)` clears frame 4; `clearKeyframes(4, 6)` clears 4, 5, 6), whereas
    /// `setSelectedFrames(start, end)` uses exclusive `end`.
    fn convert_span_args(&self, args: &[JsVal]) -> (u32, u32) {
        if let Some(st) = args.first().and_then(JsVal::as_u32) {
            let end_excl = match args.get(1).and_then(JsVal::as_u32) {
                Some(incl_end) => incl_end.max(st).saturating_add(1),
                None => st.saturating_add(1),
            };
            (st, end_excl)
        } else if let Some((st, end_excl)) = self.selected_frames {
            (st, end_excl.max(st + 1))
        } else {
            (self.s.frame, self.s.frame + 1)
        }
    }
}

fn eval_binary(op: BinOp, l: JsVal, r: JsVal) -> JsVal {
    match op {
        BinOp::Add => {
            if matches!(l, JsVal::Str(_)) || matches!(r, JsVal::Str(_)) {
                JsVal::Str(format!("{}{}", l.to_js_string(), r.to_js_string()))
            } else {
                JsVal::Num(l.as_f64().unwrap_or(0.0) + r.as_f64().unwrap_or(0.0))
            }
        }
        BinOp::Sub => JsVal::Num(l.as_f64().unwrap_or(0.0) - r.as_f64().unwrap_or(0.0)),
        BinOp::Mul => JsVal::Num(l.as_f64().unwrap_or(0.0) * r.as_f64().unwrap_or(0.0)),
        BinOp::Div => {
            let denom = r.as_f64().unwrap_or(0.0);
            if denom == 0.0 { JsVal::Num(0.0) } else { JsVal::Num(l.as_f64().unwrap_or(0.0) / denom) }
        }
        BinOp::Rem => {
            let denom = r.as_f64().unwrap_or(0.0);
            if denom == 0.0 { JsVal::Num(0.0) } else { JsVal::Num(l.as_f64().unwrap_or(0.0) % denom) }
        }
        BinOp::Eq => JsVal::Bool(js_equal(&l, &r)),
        BinOp::Ne => JsVal::Bool(!js_equal(&l, &r)),
        BinOp::Lt => JsVal::Bool(l.as_f64().unwrap_or(0.0) < r.as_f64().unwrap_or(0.0)),
        BinOp::Le => JsVal::Bool(l.as_f64().unwrap_or(0.0) <= r.as_f64().unwrap_or(0.0)),
        BinOp::Gt => JsVal::Bool(l.as_f64().unwrap_or(0.0) > r.as_f64().unwrap_or(0.0)),
        BinOp::Ge => JsVal::Bool(l.as_f64().unwrap_or(0.0) >= r.as_f64().unwrap_or(0.0)),
        BinOp::And => {
            if !l.truthy() {
                l
            } else {
                r
            }
        }
        BinOp::Or => {
            if l.truthy() {
                l
            } else {
                r
            }
        }
    }
}

fn js_equal(a: &JsVal, b: &JsVal) -> bool {
    match (a, b) {
        (JsVal::Undefined | JsVal::Null, JsVal::Undefined | JsVal::Null) => true,
        (JsVal::Num(x), JsVal::Num(y)) => (x - y).abs() <= 1e-9,
        (JsVal::Str(x), JsVal::Str(y)) => x == y,
        (JsVal::Bool(x), JsVal::Bool(y)) => x == y,
        _ => a == b,
    }
}

fn normalize_jsfl_color(val: &JsVal) -> Option<String> {
    match val {
        JsVal::Num(n) if n.is_finite() && *n >= 0.0 => {
            let rgb = (*n as u64) & 0xFF_FFFF;
            Some(format!("#{rgb:06x}"))
        }
        JsVal::Str(s) => {
            let trimmed = s.trim();
            let hex = trimmed.strip_prefix('#').or_else(|| trimmed.strip_prefix("0x")).or_else(|| trimmed.strip_prefix("0X")).unwrap_or(trimmed);
            if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                Some(format!("#{}", hex.to_ascii_lowercase()))
            } else if hex.len() == 3 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                let mut full = String::with_capacity(7);
                full.push('#');
                for c in hex.chars() {
                    let lc = c.to_ascii_lowercase();
                    full.push(lc);
                    full.push(lc);
                }
                Some(full)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn map_jsfl_layer_type(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "guide" => "guide",
        "guided" => "guided",
        "mask" => "mask",
        "masked" => "masked",
        _ => "normal",
    }
}

fn extract_jsfl_rect(arg: Option<&JsVal>) -> Result<(f64, f64, f64, f64)> {
    let Some(JsVal::Object(map)) = arg else {
        return Err(EngineError::Param("JSFL expected a rectangle object {left, top, right, bottom}".into()));
    };
    let num = |k: &str| map.get(k).and_then(JsVal::as_f64);
    let (Some(left), Some(top), Some(right), Some(bottom)) = (num("left"), num("top"), num("right"), num("bottom")) else {
        return Err(EngineError::Param("JSFL rectangle needs finite numeric left, top, right, and bottom".into()));
    };
    Ok((left, top, right, bottom))
}

fn extract_jsfl_point(arg: Option<&JsVal>) -> Result<(f64, f64)> {
    let Some(JsVal::Object(map)) = arg else {
        return Err(EngineError::Param("JSFL expected a point object {x, y}".into()));
    };
    let (Some(x), Some(y)) = (map.get("x").and_then(JsVal::as_f64), map.get("y").and_then(JsVal::as_f64)) else {
        return Err(EngineError::Param("JSFL point needs finite numeric x and y".into()));
    };
    Ok((x, y))
}
