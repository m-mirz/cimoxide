use std::collections::HashMap;
use std::path::Path;

use super::model::*;

// ---------------------------------------------------------------------------
// Public entry point
// ---------------------------------------------------------------------------

fn literals(values: &[RdfVal]) -> Vec<String> {
    values
        .iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect()
}

pub fn import_ttl_file(path: &Path) -> Result<FileResults, Box<dyn std::error::Error>> {
    let src = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let file_name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();

    let (graph, prefixes) = parse_turtle(&src)?;
    let shapes = extract_shapes(&graph);
    let sparql = extract_sparql(&graph, &prefixes);
    let (as_query, not_as_query) = super::as_query::extract(&graph, &prefixes);
    Ok(FileResults {
        file_name,
        shapes,
        prefixes,
        sparql,
        as_query,
        not_as_query,
    })
}

// ---------------------------------------------------------------------------
// RDF value types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub enum RdfVal {
    Iri(String), // simplified IRI: "cim:ACLineSegment" or "<full>"
    Str(String), // string literal
    Int(i64),
    Float(f64),
    #[allow(dead_code)]
    Bool(bool),
    List(Vec<RdfVal>), // RDF collection ( ... )
}

impl RdfVal {
    pub(super) fn as_iri(&self) -> Option<&str> {
        if let RdfVal::Iri(s) = self {
            Some(s)
        } else {
            None
        }
    }
    fn as_str(&self) -> Option<&str> {
        if let RdfVal::Str(s) = self {
            Some(s)
        } else {
            None
        }
    }
    pub(super) fn as_int(&self) -> Option<i64> {
        if let RdfVal::Int(n) = self {
            Some(*n)
        } else {
            None
        }
    }
    pub(super) fn as_float(&self) -> Option<f64> {
        match self {
            RdfVal::Float(f) => Some(*f),
            RdfVal::Int(n) => Some(*n as f64),
            _ => None,
        }
    }
    pub(super) fn as_list(&self) -> Option<&Vec<RdfVal>> {
        if let RdfVal::List(v) = self {
            Some(v)
        } else {
            None
        }
    }
}

// A subject graph: simplified-IRI subject → [(simplified-IRI predicate, value)]
pub(super) type Graph = HashMap<String, Vec<(String, RdfVal)>>;

// Return first value for a predicate on a subject, if any.
fn get_one<'g>(g: &'g Graph, subj: &str, pred: &str) -> Option<&'g RdfVal> {
    g.get(subj)?.iter().find(|(p, _)| p == pred).map(|(_, v)| v)
}

pub(super) fn get_all<'g>(g: &'g Graph, subj: &str, pred: &str) -> Vec<&'g RdfVal> {
    g.get(subj)
        .map(|pairs| {
            pairs
                .iter()
                .filter(|(p, _)| p == pred)
                .map(|(_, v)| v)
                .collect()
        })
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Lexer
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Token {
    IriRef(String),         // <...>
    PrefixedName(String),   // prefix:local or :local
    BlankNodeLabel(String), // _:label
    StringLit(String),      // "..." or '...' or """...""" or '''...'''
    Integer(i64),
    Float(f64),
    Bool(bool),
    At, // standalone @ (for @prefix / @base as keywords)
    Semicolon,
    Comma,
    Dot,
    LParen,
    RParen,
    LBracket,
    RBracket,
    DoubleCaret, // ^^
    A,           // keyword `a`
    PrefixDecl,  // @prefix
    BaseDecl,    // @base
}

struct Lexer<'a> {
    src: &'a [u8],
    pos: usize,
}

impl<'a> Lexer<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src: src.as_bytes(),
            pos: 0,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.src.get(self.pos).copied()
    }

    fn peek2(&self) -> Option<u8> {
        self.src.get(self.pos + 1).copied()
    }

    fn advance(&mut self) -> Option<u8> {
        let c = self.peek()?;
        self.pos += 1;
        Some(c)
    }

    fn skip_whitespace_and_comments(&mut self) {
        loop {
            // Skip whitespace
            while self.peek().is_some_and(|c| c.is_ascii_whitespace()) {
                self.advance();
            }
            // Skip comment
            if self.peek() == Some(b'#') {
                while self.peek().is_some_and(|c| c != b'\n') {
                    self.advance();
                }
            } else {
                break;
            }
        }
    }

    fn read_iri_ref(&mut self) -> String {
        self.advance(); // consume <
        let start = self.pos;
        while self.peek().is_some_and(|c| c != b'>') {
            self.advance();
        }
        let s = std::str::from_utf8(&self.src[start..self.pos])
            .unwrap_or("")
            .to_string();
        self.advance(); // consume >
        s
    }

    fn read_string(&mut self) -> String {
        let q = self.advance().unwrap(); // opening quote char
        // Check for triple quote
        let triple = self.peek() == Some(q) && self.peek2() == Some(q);
        if triple {
            self.advance();
            self.advance(); // consume two more
        }
        let mut s = String::new();
        loop {
            if triple {
                if self.peek() == Some(q)
                    && self.peek2() == Some(q)
                    && self.src.get(self.pos + 2).copied() == Some(q)
                {
                    self.advance();
                    self.advance();
                    self.advance();
                    break;
                }
            } else if self.peek() == Some(q) {
                self.advance();
                break;
            }
            if self.peek().is_none() {
                break;
            }
            let c = self.advance().unwrap();
            if c == b'\\' {
                match self.advance() {
                    Some(b'n') => s.push('\n'),
                    Some(b't') => s.push('\t'),
                    Some(b'r') => s.push('\r'),
                    Some(b'\\') => s.push('\\'),
                    Some(b'"') => s.push('"'),
                    Some(b'\'') => s.push('\''),
                    Some(esc) => {
                        s.push('\\');
                        s.push(esc as char);
                    }
                    None => break,
                }
            } else {
                s.push(c as char);
            }
        }
        s
    }

    fn read_blank_node_label(&mut self) -> String {
        self.advance(); // _
        self.advance(); // :
        let start = self.pos;
        while self.peek().is_some_and(|c| {
            !c.is_ascii_whitespace() && c != b',' && c != b';' && c != b'.' && c != b')'
        }) {
            self.advance();
        }
        std::str::from_utf8(&self.src[start..self.pos])
            .unwrap_or("")
            .to_string()
    }

    fn read_prefixed_name_or_keyword(&mut self) -> Token {
        let start = self.pos;
        loop {
            match self.peek() {
                None => break,
                Some(c)
                    if c.is_ascii_whitespace()
                        || c == b','
                        || c == b';'
                        || c == b'('
                        || c == b')'
                        || c == b'['
                        || c == b']'
                        || c == b'^' =>
                {
                    break;
                }
                Some(b'.') => {
                    // Only stop at '.' if the NEXT char is whitespace/EOF/special
                    // (so we don't chop "cim:Foo.bar" at the dot)
                    let next = self.src.get(self.pos + 1).copied();
                    let stop = match next {
                        None => true,
                        Some(n) => {
                            n.is_ascii_whitespace()
                                || n == b'#'
                                || n == b';'
                                || n == b','
                                || n == b')'
                                || n == b']'
                        }
                    };
                    if stop {
                        break;
                    }
                    self.advance();
                }
                _ => {
                    self.advance();
                }
            }
        }
        let s = std::str::from_utf8(&self.src[start..self.pos])
            .unwrap_or("")
            .to_string();
        match s.as_str() {
            "a" => Token::A,
            "true" => Token::Bool(true),
            "false" => Token::Bool(false),
            // SPARQL-style declarations, which Turtle 1.1 also allows: no `@`
            // and no terminating dot. NCP's DatasetMetadata file is written
            // this way, and it is imported by 17 of the 18 profile manifests,
            // so failing to recognise these loses every DM prefix binding and
            // with it every DM target class.
            "PREFIX" => Token::PrefixDecl,
            "BASE" => Token::BaseDecl,
            _ => Token::PrefixedName(s),
        }
    }

    fn read_number(&mut self, first: u8) -> Token {
        let neg = first == b'-';
        let mut s = String::new();
        if neg {
            s.push('-');
        } else {
            s.push(first as char);
        }
        let mut is_float = false;
        while let Some(c) = self.peek() {
            if c.is_ascii_digit() {
                s.push(c as char);
                self.advance();
            } else if c == b'.' && self.peek2().is_some_and(|n| n.is_ascii_digit()) {
                is_float = true;
                s.push('.');
                self.advance();
            } else if c == b'e' || c == b'E' {
                is_float = true;
                s.push(c as char);
                self.advance();
            } else {
                break;
            }
        }
        if is_float {
            Token::Float(s.parse().unwrap_or(0.0))
        } else {
            Token::Integer(s.parse().unwrap_or(0))
        }
    }

    fn next_token(&mut self) -> Option<Token> {
        self.skip_whitespace_and_comments();
        let c = self.peek()?;
        match c {
            b'<' => Some(Token::IriRef(self.read_iri_ref())),
            b'"' | b'\'' => Some(Token::StringLit(self.read_string())),
            b'_' if self.peek2() == Some(b':') => {
                Some(Token::BlankNodeLabel(self.read_blank_node_label()))
            }
            b'@' => {
                self.advance(); // consume @
                // Read the keyword part
                let start = self.pos;
                while self.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
                    self.advance();
                }
                let kw = std::str::from_utf8(&self.src[start..self.pos]).unwrap_or("");
                match kw {
                    "prefix" => Some(Token::PrefixDecl),
                    "base" => Some(Token::BaseDecl),
                    _ => Some(Token::At),
                }
            }
            b';' => {
                self.advance();
                Some(Token::Semicolon)
            }
            b',' => {
                self.advance();
                Some(Token::Comma)
            }
            b'.' => {
                self.advance();
                Some(Token::Dot)
            }
            b'(' => {
                self.advance();
                Some(Token::LParen)
            }
            b')' => {
                self.advance();
                Some(Token::RParen)
            }
            b'[' => {
                self.advance();
                Some(Token::LBracket)
            }
            b']' => {
                self.advance();
                Some(Token::RBracket)
            }
            b'^' if self.peek2() == Some(b'^') => {
                self.advance();
                self.advance();
                Some(Token::DoubleCaret)
            }
            b'^' => {
                self.advance();
                Some(Token::At)
            } // treat lone ^ as skip
            b'-' | b'+' => {
                let sign = self.advance().unwrap();
                if self.peek().is_some_and(|c| c.is_ascii_digit()) {
                    Some(self.read_number(sign))
                } else {
                    // treat as prefixed name start (unusual)
                    Some(Token::PrefixedName(String::from(sign as char)))
                }
            }
            c if c.is_ascii_digit() => {
                let d = self.advance().unwrap();
                Some(self.read_number(d))
            }
            _ => Some(self.read_prefixed_name_or_keyword()),
        }
    }

    fn tokenize(mut self) -> Vec<Token> {
        let mut tokens = Vec::new();
        while let Some(tok) = self.next_token() {
            tokens.push(tok);
        }
        tokens
    }
}

// ---------------------------------------------------------------------------
// Parser: tokens → RDF graph
// ---------------------------------------------------------------------------

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    prefixes: HashMap<String, String>, // prefix → expanded IRI (with #)
    base: String,
    graph: Graph,
    bnode_counter: usize,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self {
            tokens,
            pos: 0,
            prefixes: HashMap::new(),
            base: String::new(),
            graph: HashMap::new(),
            bnode_counter: 0,
        }
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn advance(&mut self) -> Option<&Token> {
        let t = self.tokens.get(self.pos)?;
        self.pos += 1;
        Some(t)
    }

    fn skip_until_statement_end(&mut self) {
        // Skip tokens until we see a Dot at statement level (heuristic: depth 0).
        let mut depth = 0i32;
        loop {
            match self.peek() {
                None => break,
                Some(Token::LParen) | Some(Token::LBracket) => {
                    depth += 1;
                    self.advance();
                }
                Some(Token::RParen) | Some(Token::RBracket) => {
                    if depth > 0 {
                        depth -= 1;
                    }
                    self.advance();
                }
                Some(Token::Dot) if depth == 0 => {
                    self.advance();
                    break;
                }
                _ => {
                    self.advance();
                }
            }
        }
    }

    fn new_bnode(&mut self) -> String {
        let id = format!("_:b{}", self.bnode_counter);
        self.bnode_counter += 1;
        id
    }

    fn simplify(&self, iri: &str) -> String {
        // If it's already a prefixed name, return as-is
        if !iri.starts_with("http") && !iri.starts_with("urn") && !iri.starts_with("_:") {
            return iri.to_string();
        }
        // Try to match against known prefixes
        for (prefix, expanded) in &self.prefixes {
            if iri.starts_with(expanded.as_str()) {
                return format!("{}:{}", prefix, &iri[expanded.len()..]);
            }
        }
        // Return full IRI in angle brackets
        format!("<{iri}>")
    }

    fn token_to_iri(&self, tok: &Token) -> Option<String> {
        match tok {
            Token::IriRef(s) => Some(self.simplify(s)),
            Token::PrefixedName(s) => Some(s.clone()),
            Token::A => Some("rdf:type".to_string()),
            _ => None,
        }
    }

    fn parse_collection(&mut self) -> RdfVal {
        // Already consumed '('
        let mut items = Vec::new();
        loop {
            match self.peek() {
                None | Some(Token::RParen) => {
                    self.advance();
                    break;
                }
                Some(Token::LBracket) => {
                    self.advance();
                    let bnode = self.parse_blank_node_body();
                    items.push(RdfVal::Iri(bnode));
                }
                _ => {
                    if let Some(val) = self.parse_object() {
                        items.push(val);
                    } else {
                        self.advance(); // skip unknown
                    }
                }
            }
        }
        RdfVal::List(items)
    }

    fn parse_blank_node_body(&mut self) -> String {
        // Already consumed '['; parse predicate-object pairs until ']'
        let id = self.new_bnode();
        loop {
            match self.peek() {
                None | Some(Token::RBracket) => {
                    self.advance();
                    break;
                }
                Some(Token::Semicolon) => {
                    self.advance();
                    continue;
                }
                Some(Token::Dot) => {
                    break;
                } // shouldn't happen inside []
                _ => {
                    // predicate
                    let pred = match self.advance().cloned() {
                        Some(t) => match self.token_to_iri(&t) {
                            Some(p) => p,
                            None => {
                                self.skip_until_statement_end();
                                break;
                            }
                        },
                        None => break,
                    };
                    // object(s)
                    loop {
                        if let Some(val) = self.parse_object() {
                            self.graph
                                .entry(id.clone())
                                .or_default()
                                .push((pred.clone(), val));
                        }
                        match self.peek() {
                            Some(Token::Comma) => {
                                self.advance();
                            }
                            _ => break,
                        }
                    }
                }
            }
        }
        id
    }

    fn parse_object(&mut self) -> Option<RdfVal> {
        let tok = self.advance()?.clone();
        match &tok {
            Token::IriRef(s) => Some(RdfVal::Iri(self.simplify(s))),
            Token::PrefixedName(s) => Some(RdfVal::Iri(s.clone())),
            Token::A => Some(RdfVal::Iri("rdf:type".to_string())),
            Token::BlankNodeLabel(s) => Some(RdfVal::Iri(format!("_:{s}"))),
            Token::StringLit(s) => {
                let val = s.clone();
                // Consume optional language tag or datatype
                match self.peek() {
                    Some(Token::At) => {
                        self.advance();
                    } // @langcode — Token::At already includes the tag
                    Some(Token::DoubleCaret) => {
                        self.advance(); // ^^
                        // Coerce to numeric type based on xsd datatype
                        if let Some(dt_tok) = self.advance().cloned() {
                            let dt = self.token_to_iri(&dt_tok).unwrap_or_default();
                            match dt.as_str() {
                                "xsd:float"
                                | "xsd:double"
                                | "xsd:decimal"
                                | "<http://www.w3.org/2001/XMLSchema#float>"
                                | "<http://www.w3.org/2001/XMLSchema#double>"
                                | "<http://www.w3.org/2001/XMLSchema#decimal>" => {
                                    if let Ok(f) = val.trim().parse::<f64>() {
                                        return Some(RdfVal::Float(f));
                                    }
                                }
                                "xsd:integer"
                                | "xsd:int"
                                | "xsd:long"
                                | "<http://www.w3.org/2001/XMLSchema#integer>"
                                | "<http://www.w3.org/2001/XMLSchema#int>"
                                | "<http://www.w3.org/2001/XMLSchema#long>" => {
                                    if let Ok(n) = val.trim().parse::<i64>() {
                                        return Some(RdfVal::Int(n));
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
                Some(RdfVal::Str(val))
            }
            Token::Integer(n) => Some(RdfVal::Int(*n)),
            Token::Float(f) => Some(RdfVal::Float(*f)),
            Token::Bool(b) => Some(RdfVal::Bool(*b)),
            Token::LParen => Some(self.parse_collection()),
            Token::LBracket => {
                let bnode = self.parse_blank_node_body();
                Some(RdfVal::Iri(bnode))
            }
            Token::DoubleCaret => {
                // Typed literal: value was already consumed; skip the type token
                self.advance();
                None
            }
            _ => None,
        }
    }

    fn parse(&mut self) {
        loop {
            match self.peek().cloned() {
                None => break,
                Some(Token::PrefixDecl) => {
                    self.advance();
                    // prefix name: <uri>
                    let prefix = match self.advance().cloned() {
                        Some(Token::PrefixedName(s)) => s.trim_end_matches(':').to_string(),
                        _ => {
                            self.skip_until_statement_end();
                            continue;
                        }
                    };
                    let expanded = match self.advance().cloned() {
                        Some(Token::IriRef(s)) => s,
                        _ => {
                            self.skip_until_statement_end();
                            continue;
                        }
                    };
                    // Consume optional dot
                    if self.peek() == Some(&Token::Dot) {
                        self.advance();
                    }
                    self.prefixes.insert(prefix, expanded);
                }
                Some(Token::BaseDecl) => {
                    self.advance();
                    if let Some(Token::IriRef(s)) = self.advance().cloned() {
                        self.base = s;
                    }
                    if self.peek() == Some(&Token::Dot) {
                        self.advance();
                    }
                }
                Some(Token::Dot) => {
                    self.advance();
                }
                Some(Token::Semicolon) | Some(Token::Comma) => {
                    self.advance();
                }
                _ => {
                    // Parse a subject
                    let subj = match self.advance().cloned() {
                        Some(Token::IriRef(s)) => self.simplify(&s),
                        Some(Token::PrefixedName(s)) => s,
                        Some(Token::BlankNodeLabel(s)) => format!("_:{s}"),
                        Some(Token::LBracket) => self.parse_blank_node_body(),
                        Some(Token::A) => "rdf:type".to_string(),
                        _ => {
                            self.skip_until_statement_end();
                            continue;
                        }
                    };

                    // Parse predicate-object pairs
                    loop {
                        // End of statement?
                        match self.peek() {
                            None | Some(Token::Dot) => {
                                self.advance();
                                break;
                            }
                            Some(Token::Semicolon) => {
                                self.advance();
                                continue;
                            }
                            _ => {}
                        }

                        let pred_tok = match self.advance().cloned() {
                            Some(t) => t,
                            None => break,
                        };
                        let pred = match self.token_to_iri(&pred_tok) {
                            Some(p) => p,
                            None => {
                                self.skip_until_statement_end();
                                break;
                            }
                        };

                        // Object(s)
                        loop {
                            if let Some(val) = self.parse_object() {
                                self.graph
                                    .entry(subj.clone())
                                    .or_default()
                                    .push((pred.clone(), val));
                            }
                            // Typed literal suffix after string
                            match self.peek() {
                                Some(Token::Comma) => {
                                    self.advance();
                                }
                                _ => break,
                            }
                        }

                        // After object(s), expect ; or .
                        match self.peek() {
                            Some(Token::Semicolon) => {
                                self.advance();
                            }
                            Some(Token::Dot) | None => {}
                            _ => {}
                        }
                    }
                }
            }
        }
    }
}

fn parse_turtle(src: &str) -> Result<(Graph, HashMap<String, String>), Box<dyn std::error::Error>> {
    let tokens = Lexer::new(src).tokenize();
    let mut parser = Parser::new(tokens);
    parser.parse();
    Ok((parser.graph, parser.prefixes))
}

// ---------------------------------------------------------------------------
// Shape extraction
// ---------------------------------------------------------------------------

const SH_NODE_SHAPE: &str = "sh:NodeShape";
const SH_PROPERTY_SHAPE: &str = "sh:PropertyShape";
const RDF_TYPE: &str = "rdf:type";

fn extract_shapes(g: &Graph) -> Vec<ShapeInfo> {
    // Find all NodeShape subjects
    let mut node_shapes: Vec<String> = g
        .keys()
        .filter(|s| {
            get_all(g, s, RDF_TYPE)
                .iter()
                .any(|v| v.as_iri() == Some(SH_NODE_SHAPE))
        })
        .cloned()
        .collect();
    node_shapes.sort();

    node_shapes
        .into_iter()
        .filter_map(|id| build_node_shape(g, &id))
        .collect()
}

fn build_node_shape(g: &Graph, id: &str) -> Option<ShapeInfo> {
    // Targets from sh:targetClass and sh:targetNode (deduplicated)
    let mut seen_targets = std::collections::HashSet::new();
    let mut targets: Vec<TargetInfo> = get_all(g, id, "sh:targetClass")
        .into_iter()
        .filter_map(|v| v.as_iri())
        .filter(|iri| seen_targets.insert(iri.to_string()))
        .map(|iri| TargetInfo {
            kind: "targetClass".to_string(),
            value: iri.to_string(),
        })
        .collect();

    // sh:targetNode targets a specific RDF individual rather than a class.
    // The individual is not in the schema, so the codegen will skip it — but
    // the simplify stage needs the target to report structural drops.
    for v in get_all(g, id, "sh:targetNode") {
        if let Some(iri) = v.as_iri()
            && seen_targets.insert(iri.to_string())
        {
            targets.push(TargetInfo {
                kind: "targetNode".to_string(),
                value: iri.to_string(),
            });
        }
    }

    // sh:targetSubjectsOf / sh:targetObjectsOf target every subject/object of a given
    // predicate rather than a class or fixed node. Like sh:targetNode, codegen has no
    // concrete class to generate checks against, but the shape (and its nested
    // sh:sparql constraints) must still survive so the report/skip pipeline sees it
    // instead of the whole shape silently vanishing (see e.g.
    // 61970-600-2_IdentifiedObjectCommon_AP-Con-Complex-SHACL.ttl, where every shape
    // uses sh:targetSubjectsOf).
    for (pred, kind) in [
        ("sh:targetSubjectsOf", "targetSubjectsOf"),
        ("sh:targetObjectsOf", "targetObjectsOf"),
    ] {
        for v in get_all(g, id, pred) {
            if let Some(iri) = v.as_iri() {
                let key = format!("{kind}:{iri}");
                if seen_targets.insert(key) {
                    targets.push(TargetInfo {
                        kind: kind.to_string(),
                        value: iri.to_string(),
                    });
                }
            }
        }
    }

    // sh:target [ a sh:SPARQLTarget ; sh:select "..." ] — a custom target defined by a
    // SPARQL query, given as a blank node. There's no SPARQL evaluator in this codebase
    // (see the analogous sh:sparql *constraint* handling below) so the target set can't
    // actually be resolved, but the shape must still survive parsing rather than being
    // dropped outright (see e.g. 61970-301_Equipment-AP-Con-Complex-SHACL.ttl's
    // equ:PowerTransformer-twoWinding).
    for v in get_all(g, id, "sh:target") {
        if let Some(bnode_id) = v.as_iri() {
            let is_sparql_target = get_all(g, bnode_id, RDF_TYPE)
                .iter()
                .any(|t| t.as_iri() == Some("sh:SPARQLTarget"));
            if is_sparql_target && seen_targets.insert(bnode_id.to_string()) {
                targets.push(TargetInfo {
                    kind: "sparqlTarget".to_string(),
                    value: bnode_id.to_string(),
                });
            }
        }
    }

    if targets.is_empty() {
        return None; // Skip shapes with no recognised target
    }

    // Nested property shapes from sh:property (may be List or individual IRIs)
    let prop_refs: Vec<String> = collect_iri_list(g, id, "sh:property");

    let mut properties: Vec<ShapeInfo> = prop_refs
        .into_iter()
        .filter_map(|prop_id| build_property_shape(g, &prop_id))
        .collect();

    // Also handle sh:or / sh:and / sh:not / sh:xone directly on a NodeShape
    // by extracting any sh:PropertyShape constraints inside
    for nested_id in nested_shape_ids(g, id) {
        if let Some(ps) = build_property_shape(g, &nested_id) {
            properties.push(ps);
        }
    }

    let name = get_str(g, id, "sh:name").unwrap_or_default();
    let description = get_str(g, id, "sh:description").unwrap_or_default();
    let constraints = extract_node_compound_constraints(g, id, &name, &description);

    Some(ShapeInfo {
        id: id.to_string(),
        targets,
        path: Vec::new(),
        name,
        description,
        constraints,
        properties,
        closed: closed_properties(g, id),
        deactivated: is_deactivated(g, id),
    })
}

// ---------------------------------------------------------------------------
// SPARQL constraints
// ---------------------------------------------------------------------------

/// Every `sh:sparql` constraint in the graph, with its shape's targets, path,
/// severity and texts, sorted by shape and constraint id.
///
/// A constraint on a property shape takes its focus nodes from the node shapes
/// that list it in `sh:property`, and from any targets of its own.
fn extract_sparql(g: &Graph, file_prefixes: &HashMap<String, String>) -> Vec<SparqlConstraint> {
    // Property shape → the node shapes it is a property of.
    let mut parents: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut subjects: Vec<&String> = g.keys().collect();
    subjects.sort();
    for subject in &subjects {
        for property in collect_iri_list(g, subject, "sh:property") {
            if let Some((key, _)) = g.get_key_value(property.as_str()) {
                parents
                    .entry(key.as_str())
                    .or_default()
                    .push(subject.as_str());
            }
        }
    }

    let mut out = Vec::new();
    for shape in subjects {
        let constraints = collect_iri_list(g, shape, "sh:sparql");
        if constraints.is_empty() {
            continue;
        }
        let mut targets = sparql_targets(g, shape, file_prefixes);
        for parent in parents.get(shape.as_str()).into_iter().flatten() {
            for t in sparql_targets(g, parent, file_prefixes) {
                if !targets.contains(&t) {
                    targets.push(t);
                }
            }
        }
        let severity = get_str(g, shape, "sh:severity").unwrap_or_else(|| "sh:Violation".into());
        let shape_message = get_str(g, shape, "sh:message").unwrap_or_default();
        for constraint in constraints {
            let Some(select) = get_str(g, &constraint, "sh:select") else {
                continue;
            };
            out.push(SparqlConstraint {
                rule_id: if shape.starts_with("_:") {
                    constraint.clone()
                } else {
                    shape.clone()
                },
                constraint_id: constraint.clone(),
                targets: targets.clone(),
                path: extract_path(g, shape),
                query: query(g, &constraint, select, file_prefixes),
                severity: severity.clone(),
                message: get_str(g, &constraint, "sh:message")
                    .unwrap_or_else(|| shape_message.clone()),
                name: get_str(g, shape, "sh:name").unwrap_or_default(),
                description: get_str(g, shape, "sh:description").unwrap_or_default(),
                deactivated: is_deactivated(g, shape) || is_deactivated(g, &constraint),
            });
        }
    }
    out
}

/// A shape's own targets, a SPARQL target's query included.
pub(super) fn sparql_targets(
    g: &Graph,
    id: &str,
    file_prefixes: &HashMap<String, String>,
) -> Vec<SparqlTarget> {
    let mut targets = Vec::new();
    let mut push = |t: SparqlTarget| {
        if !targets.contains(&t) {
            targets.push(t);
        }
    };
    for (pred, make) in [
        (
            "sh:targetClass",
            SparqlTarget::Class as fn(String) -> SparqlTarget,
        ),
        ("sh:targetNode", SparqlTarget::Node),
        ("sh:targetSubjectsOf", SparqlTarget::SubjectsOf),
        ("sh:targetObjectsOf", SparqlTarget::ObjectsOf),
    ] {
        for v in get_all(g, id, pred) {
            if let Some(iri) = v.as_iri() {
                push(make(iri.to_string()));
            }
        }
    }
    for v in get_all(g, id, "sh:target") {
        let Some(node) = v.as_iri() else { continue };
        let is_sparql = get_all(g, node, RDF_TYPE)
            .iter()
            .any(|t| t.as_iri() == Some("sh:SPARQLTarget"));
        if let (true, Some(select)) = (is_sparql, get_str(g, node, "sh:select")) {
            push(SparqlTarget::Select(query(g, node, select, file_prefixes)));
        }
    }
    targets
}

/// `select` with the prefixes `id` declares, or the file's where it declares none.
fn query(
    g: &Graph,
    id: &str,
    select: String,
    file_prefixes: &HashMap<String, String>,
) -> SparqlQuery {
    let prefixes = declared_prefixes(g, id);
    if prefixes.is_empty() {
        let mut prefixes: Vec<(String, String)> = file_prefixes
            .iter()
            .map(|(p, ns)| (p.clone(), ns.clone()))
            .collect();
        prefixes.sort();
        SparqlQuery {
            select,
            prefixes,
            declared: false,
        }
    } else {
        SparqlQuery {
            select,
            prefixes,
            declared: true,
        }
    }
}

/// The `(prefix, namespace)` pairs `id`'s `sh:prefixes` nodes declare.
fn declared_prefixes(g: &Graph, id: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for node in collect_iri_list(g, id, "sh:prefixes") {
        for declaration in collect_iri_list(g, &node, "sh:declare") {
            if let (Some(prefix), Some(namespace)) = (
                get_str(g, &declaration, "sh:prefix"),
                get_str(g, &declaration, "sh:namespace"),
            ) && !out.iter().any(|(p, _)| *p == prefix)
            {
                out.push((prefix, namespace));
            }
        }
    }
    out
}

/// The allowed property set of an `sh:closed true` NodeShape, or `None` when
/// the shape is not closed.
///
/// Deliberately re-reads `sh:property` instead of using the already-built
/// property shapes: the allowed set is written as `[ sh:path X ]` blank nodes
/// carrying no constraint, and `build_property_shape` returns `None` for those
/// because it has nothing to check. They are exactly what is needed here.
fn closed_properties(g: &Graph, id: &str) -> Option<Vec<String>> {
    let closed = match get_one(g, id, "sh:closed") {
        Some(RdfVal::Bool(b)) => *b,
        _ => false,
    };
    if !closed {
        return None;
    }
    let mut allowed: Vec<String> = Vec::new();
    for prop_id in collect_iri_list(g, id, "sh:property") {
        allowed.extend(extract_path(g, &prop_id));
    }
    // sh:ignoredProperties is a collection of bare predicate IRIs (in practice
    // just rdf:type) that closedness must not flag.
    for val in get_all(g, id, "sh:ignoredProperties") {
        if let Some(items) = val.as_list() {
            allowed.extend(items.iter().filter_map(|i| i.as_iri()).map(str::to_string));
        }
    }
    allowed.sort();
    allowed.dedup();
    Some(allowed)
}

/// `sh:deactivated true` — the schema switched this shape off.
///
/// Honoured for both node and property shapes: in NCP it appears on property
/// shapes that would otherwise contribute a live `sh:in` check.
pub(super) fn is_deactivated(g: &Graph, id: &str) -> bool {
    matches!(get_one(g, id, "sh:deactivated"), Some(RdfVal::Bool(true)))
}

/// Extract compound node constraints (sh:or, sh:and, sh:xone) from a NodeShape.
/// Each constraint's sub-shape branches are stored as ShaclValue::Shapes.
fn extract_node_compound_constraints(
    g: &Graph,
    id: &str,
    name: &str,
    description: &str,
) -> Vec<ConstraintInfo> {
    let severity = get_str(g, id, "sh:severity").unwrap_or_else(|| "sh:Violation".to_string());
    let message = get_str(g, id, "sh:message").unwrap_or_default();
    let mut constraints = Vec::new();

    for (pred, component) in &[
        ("sh:xone", "sh:XoneConstraintComponent"),
        ("sh:or", "sh:OrConstraintComponent"),
        ("sh:and", "sh:AndConstraintComponent"),
    ] {
        for val in get_all(g, id, pred) {
            let items = match val.as_list() {
                Some(v) => v,
                None => continue,
            };
            let mut branches: Vec<Vec<ConstraintInfo>> = Vec::new();
            let mut negated: Vec<String> = Vec::new();
            let mut unsupported: Vec<String> = Vec::new();
            for item in items {
                let Some(node) = item.as_iri() else { continue };
                // `[ sh:not X ]`: the branch conforms when X does not.
                let (target, negate) = match get_one(g, node, "sh:not").and_then(|v| v.as_iri()) {
                    Some(x) => {
                        unsupported.extend(unsupported_predicates(g, node, &["sh:not"]));
                        (x, true)
                    }
                    None => (node, false),
                };
                let (branch, unsup) = shape_constraints(g, target);
                unsupported.extend(unsup);
                if branch.is_empty() {
                    continue;
                }
                if negate {
                    negated.push(branches.len().to_string());
                }
                branches.push(branch);
            }
            if branches.len() < 2 {
                continue;
            }
            unsupported.sort();
            unsupported.dedup();
            let mut payload = HashMap::new();
            payload.insert("branches".to_string(), ShaclValue::Shapes(branches));
            payload.insert(NEGATED.to_string(), ShaclValue::List(negated));
            payload.insert(UNSUPPORTED.to_string(), ShaclValue::List(unsupported));
            constraints.push(ConstraintInfo {
                path: Vec::new(),
                severity: severity.clone(),
                message: message.clone(),
                name: name.to_string(),
                description: description.to_string(),
                component: component.to_string(),
                payload,
                rule_id: id.to_string(),
            });
        }
    }
    constraints
}

/// Predicates on a shape node, other than `also`, that a logical branch
/// cannot carry: neither turned into a constraint nor safe to ignore.
fn unsupported_predicates(g: &Graph, node: &str, also: &[&str]) -> Vec<String> {
    const UNDERSTOOD: &[&str] = &[
        "sh:path",
        "sh:minCount",
        "sh:maxCount",
        "sh:hasValue",
        "sh:in",
        // Annotations: no effect on conformance.
        RDF_TYPE,
        "sh:name",
        "sh:description",
        "sh:message",
        "sh:severity",
        "sh:order",
        "sh:group",
    ];
    g.get(node)
        .into_iter()
        .flatten()
        .map(|(p, _)| p.as_str())
        .filter(|p| !UNDERSTOOD.contains(p) && !also.contains(p))
        .map(str::to_string)
        .collect()
}

/// Every constraint a logical branch's shape node states, and the predicates
/// it uses that a branch cannot carry.
///
/// Covers a property shape's own path constraints, its `sh:qualifiedValueShape`
/// (only a nested `sh:in` / `sh:hasValue`), and a node shape's nested
/// `sh:property` shapes, each with its own path.
fn shape_constraints(g: &Graph, node: &str) -> (Vec<ConstraintInfo>, Vec<String>) {
    let mut constraints = extract_branch_constraints(g, node);
    let mut unsupported = unsupported_predicates(
        g,
        node,
        &[
            "sh:property",
            "sh:qualifiedValueShape",
            "sh:qualifiedMinCount",
        ],
    );

    if let Some(qmin) = get_one(g, node, "sh:qualifiedMinCount").and_then(|v| v.as_int()) {
        match get_one(g, node, "sh:qualifiedValueShape").and_then(|v| v.as_iri()) {
            Some(inner) => {
                // The inner shape has no path of its own; it constrains the
                // values of the outer one.
                unsupported.extend(unsupported_predicates(g, inner, &[]));
                let mut payload = HashMap::new();
                payload.insert("qualifiedMinCount".to_string(), ShaclValue::Int(qmin));
                payload.insert(
                    "shape".to_string(),
                    ShaclValue::Shapes(vec![extract_branch_constraints(g, inner)]),
                );
                constraints.push(ConstraintInfo {
                    path: extract_path(g, node),
                    severity: String::new(),
                    message: String::new(),
                    name: String::new(),
                    description: String::new(),
                    component: "sh:QualifiedMinCountConstraintComponent".to_string(),
                    payload,
                    rule_id: String::new(),
                });
            }
            None => unsupported.push("sh:qualifiedMinCount".to_string()),
        }
    }

    for prop in collect_iri_list(g, node, "sh:property") {
        let (nested, unsup) = shape_constraints(g, &prop);
        constraints.extend(nested);
        unsupported.extend(unsup);
    }
    (constraints, unsupported)
}

/// Extract constraints from a single compound-shape branch blank node.
/// Handles direct sh:path, sh:minCount, sh:maxCount, sh:hasValue, sh:in.
fn extract_branch_constraints(g: &Graph, bnode_id: &str) -> Vec<ConstraintInfo> {
    let mut constraints = Vec::new();
    let path = extract_path(g, bnode_id);

    let mk = |component: &str, key: &str, val: ShaclValue, path: Vec<String>| -> ConstraintInfo {
        let mut payload = HashMap::new();
        payload.insert(key.to_string(), val);
        ConstraintInfo {
            path,
            severity: String::new(),
            message: String::new(),
            name: String::new(),
            description: String::new(),
            component: component.to_string(),
            payload,
            rule_id: String::new(),
        }
    };

    if let Some(n) = get_one(g, bnode_id, "sh:minCount").and_then(|v| v.as_int()) {
        constraints.push(mk(
            "sh:MinCountConstraintComponent",
            "minCount",
            ShaclValue::Int(n),
            path.clone(),
        ));
    }
    if let Some(n) = get_one(g, bnode_id, "sh:maxCount").and_then(|v| v.as_int()) {
        constraints.push(mk(
            "sh:MaxCountConstraintComponent",
            "maxCount",
            ShaclValue::Int(n),
            path.clone(),
        ));
    }
    if let Some(v) = get_one(g, bnode_id, "sh:hasValue") {
        let sv = v.as_iri().or_else(|| v.as_str()).map(str::to_string);
        if let Some(s) = sv {
            let mut c = mk(
                "sh:HasValueConstraintComponent",
                "hasValue",
                ShaclValue::Str(s),
                path.clone(),
            );
            c.payload.insert(
                LITERALS.to_string(),
                ShaclValue::List(literals(std::slice::from_ref(v))),
            );
            constraints.push(c);
        }
    }
    if let Some(in_list) = get_one(g, bnode_id, "sh:in").and_then(|v| v.as_list()) {
        let values: Vec<String> = in_list
            .iter()
            .filter_map(|v| v.as_iri().or_else(|| v.as_str()).map(str::to_string))
            .collect();
        if !values.is_empty() {
            let mut c = mk(
                "sh:InConstraintComponent",
                "in",
                ShaclValue::List(values),
                path.clone(),
            );
            c.payload
                .insert(LITERALS.to_string(), ShaclValue::List(literals(in_list)));
            constraints.push(c);
        }
    }
    constraints
}

fn build_property_shape(g: &Graph, id: &str) -> Option<ShapeInfo> {
    // Confirm it's a PropertyShape (or unnamed shape with sh:path)
    let is_prop = get_all(g, id, RDF_TYPE)
        .iter()
        .any(|v| v.as_iri() == Some(SH_PROPERTY_SHAPE));
    let has_path = g
        .get(id)
        .is_some_and(|pairs| pairs.iter().any(|(p, _)| p == "sh:path"));
    if !is_prop && !has_path && !id.starts_with("_:") {
        return None;
    }

    let path = extract_path(g, id);
    let name = get_str(g, id, "sh:name").unwrap_or_default();
    let description = get_str(g, id, "sh:description").unwrap_or_default();
    let message = get_str(g, id, "sh:message").unwrap_or_default();
    let severity = get_str(g, id, "sh:severity")
        .or_else(|| {
            get_all(g, id, "sh:severity")
                .into_iter()
                .find_map(|v| v.as_iri().map(str::to_string))
        })
        .unwrap_or_else(|| "sh:Violation".to_string());

    // Collect constraints from this shape
    let mut constraints = Vec::new();

    // sh:minCount / sh:maxCount
    // When both min and max are present: (1,1) stays as a single Required constraint;
    // all other combinations generate separate MinCount and MaxCount constraints so
    // that the unique-pattern count matches cimgo (which always splits them).
    if let Some(min) = get_one(g, id, "sh:minCount").and_then(|v| v.as_int()) {
        let max = get_one(g, id, "sh:maxCount").and_then(|v| v.as_int());
        if min == 1 && max == Some(1) {
            // Required: single constraint
            let mut payload = HashMap::new();
            payload.insert("minCount".to_string(), ShaclValue::Int(1));
            payload.insert("maxCount".to_string(), ShaclValue::Int(1));
            constraints.push(ConstraintInfo {
                path: path.clone(),
                severity: severity.clone(),
                message: message.clone(),
                name: name.clone(),
                description: description.clone(),
                component: "sh:RequiredConstraintComponent".to_string(),
                payload,
                rule_id: id.to_string(),
            });
        } else {
            // Separate MinCount and MaxCount constraints
            {
                let mut payload = HashMap::new();
                payload.insert("minCount".to_string(), ShaclValue::Int(min));
                constraints.push(ConstraintInfo {
                    path: path.clone(),
                    severity: severity.clone(),
                    message: message.clone(),
                    name: name.clone(),
                    description: description.clone(),
                    component: "sh:MinCountConstraintComponent".to_string(),
                    payload,
                    rule_id: id.to_string(),
                });
            }
            if let Some(m) = max {
                let mut payload = HashMap::new();
                payload.insert("maxCount".to_string(), ShaclValue::Int(m));
                constraints.push(ConstraintInfo {
                    path: path.clone(),
                    severity: severity.clone(),
                    message: message.clone(),
                    name: name.clone(),
                    description: description.clone(),
                    component: "sh:MaxCountConstraintComponent".to_string(),
                    payload,
                    rule_id: id.to_string(),
                });
            }
        }
    } else if let Some(max) = get_one(g, id, "sh:maxCount").and_then(|v| v.as_int()) {
        let mut payload = HashMap::new();
        payload.insert("maxCount".to_string(), ShaclValue::Int(max));
        constraints.push(ConstraintInfo {
            path: path.clone(),
            severity: severity.clone(),
            message: message.clone(),
            name: name.clone(),
            description: description.clone(),
            component: "sh:MaxCountConstraintComponent".to_string(),
            payload,
            rule_id: id.to_string(),
        });
    }

    // sh:datatype
    if let Some(dt) = get_one(g, id, "sh:datatype").and_then(|v| v.as_iri()) {
        let mut payload = HashMap::new();
        payload.insert("datatype".to_string(), ShaclValue::Str(dt.to_string()));
        constraints.push(ConstraintInfo {
            path: path.clone(),
            severity: severity.clone(),
            message: message.clone(),
            name: name.clone(),
            description: description.clone(),
            component: "sh:DatatypeConstraintComponent".to_string(),
            payload,
            rule_id: id.to_string(),
        });
    }

    // sh:nodeKind
    if let Some(nk) = get_one(g, id, "sh:nodeKind").and_then(|v| v.as_iri()) {
        let mut payload = HashMap::new();
        payload.insert("nodeKind".to_string(), ShaclValue::Str(nk.to_string()));
        constraints.push(ConstraintInfo {
            path: path.clone(),
            severity: severity.clone(),
            message: message.clone(),
            name: name.clone(),
            description: description.clone(),
            component: "sh:NodeKindConstraintComponent".to_string(),
            payload,
            rule_id: id.to_string(),
        });
    }

    // sh:class
    for class_val in get_all(g, id, "sh:class") {
        if let Some(class) = class_val.as_iri() {
            let mut payload = HashMap::new();
            payload.insert("class".to_string(), ShaclValue::Str(class.to_string()));
            constraints.push(ConstraintInfo {
                path: path.clone(),
                severity: severity.clone(),
                message: message.clone(),
                name: name.clone(),
                description: description.clone(),
                component: "sh:ClassConstraintComponent".to_string(),
                payload,
                rule_id: id.to_string(),
            });
        }
    }

    // sh:in
    if let Some(in_list) = get_one(g, id, "sh:in").and_then(|v| v.as_list()) {
        let values: Vec<String> = in_list
            .iter()
            .filter_map(|v| {
                v.as_iri()
                    .map(str::to_string)
                    .or_else(|| v.as_str().map(str::to_string))
            })
            .collect();
        let mut payload = HashMap::new();
        payload.insert("in".to_string(), ShaclValue::List(values));
        payload.insert(LITERALS.to_string(), ShaclValue::List(literals(in_list)));
        constraints.push(ConstraintInfo {
            path: path.clone(),
            severity: severity.clone(),
            message: message.clone(),
            name: name.clone(),
            description: description.clone(),
            component: "sh:InConstraintComponent".to_string(),
            payload,
            rule_id: id.to_string(),
        });
    }

    // sh:hasValue
    if let Some(v) = get_one(g, id, "sh:hasValue") {
        let val = v
            .as_iri()
            .map(str::to_string)
            .or_else(|| v.as_str().map(str::to_string));
        if let Some(hv) = val {
            let mut payload = HashMap::new();
            payload.insert("hasValue".to_string(), ShaclValue::Str(hv));
            payload.insert(
                LITERALS.to_string(),
                ShaclValue::List(literals(std::slice::from_ref(v))),
            );
            constraints.push(ConstraintInfo {
                path: path.clone(),
                severity: severity.clone(),
                message: message.clone(),
                name: name.clone(),
                description: description.clone(),
                component: "sh:HasValueConstraintComponent".to_string(),
                payload,
                rule_id: id.to_string(),
            });
        }
    }

    // sh:pattern
    if let Some(pat) = get_str(g, id, "sh:pattern") {
        let mut payload = HashMap::new();
        payload.insert("pattern".to_string(), ShaclValue::Str(pat));
        if let Some(flags) = get_str(g, id, "sh:flags") {
            payload.insert("flags".to_string(), ShaclValue::Str(flags));
        }
        constraints.push(ConstraintInfo {
            path: path.clone(),
            severity: severity.clone(),
            message: message.clone(),
            name: name.clone(),
            description: description.clone(),
            component: "sh:PatternConstraintComponent".to_string(),
            payload,
            rule_id: id.to_string(),
        });
    }

    // sh:length — exact string length; CGMES uses it for fixed-width codes (e.g. the
    // 16-character energyIdentCodeEic), which earlier releases expressed as sh:sparql.
    if let Some(n) = get_one(g, id, "sh:length").and_then(|v| v.as_int()) {
        let mut payload = HashMap::new();
        payload.insert("length".to_string(), ShaclValue::Int(n));
        constraints.push(ConstraintInfo {
            path: path.clone(),
            severity: severity.clone(),
            message: message.clone(),
            name: name.clone(),
            description: description.clone(),
            component: "sh:LengthConstraintComponent".to_string(),
            payload,
            rule_id: id.to_string(),
        });
    }

    // sh:minLength / sh:maxLength
    if let Some(n) = get_one(g, id, "sh:minLength").and_then(|v| v.as_int()) {
        let mut payload = HashMap::new();
        payload.insert("minLength".to_string(), ShaclValue::Int(n));
        constraints.push(ConstraintInfo {
            path: path.clone(),
            severity: severity.clone(),
            message: message.clone(),
            name: name.clone(),
            description: description.clone(),
            component: "sh:MinLengthConstraintComponent".to_string(),
            payload,
            rule_id: id.to_string(),
        });
    }
    if let Some(n) = get_one(g, id, "sh:maxLength").and_then(|v| v.as_int()) {
        let mut payload = HashMap::new();
        payload.insert("maxLength".to_string(), ShaclValue::Int(n));
        constraints.push(ConstraintInfo {
            path: path.clone(),
            severity: severity.clone(),
            message: message.clone(),
            name: name.clone(),
            description: description.clone(),
            component: "sh:MaxLengthConstraintComponent".to_string(),
            payload,
            rule_id: id.to_string(),
        });
    }

    // sh:minExclusive / sh:maxExclusive / sh:minInclusive / sh:maxInclusive
    for (pred, comp) in &[
        ("sh:minExclusive", "sh:MinExclusiveConstraintComponent"),
        ("sh:maxExclusive", "sh:MaxExclusiveConstraintComponent"),
        ("sh:minInclusive", "sh:MinInclusiveConstraintComponent"),
        ("sh:maxInclusive", "sh:MaxInclusiveConstraintComponent"),
    ] {
        if let Some(val) = get_one(g, id, pred).and_then(|v| v.as_float()) {
            let mut payload = HashMap::new();
            payload.insert(
                pred.trim_start_matches("sh:").to_string(),
                ShaclValue::Float(val),
            );
            constraints.push(ConstraintInfo {
                path: path.clone(),
                severity: severity.clone(),
                message: message.clone(),
                name: name.clone(),
                description: description.clone(),
                component: comp.to_string(),
                payload,
                rule_id: id.to_string(),
            });
        }
    }

    // sh:or — collect class values from blank-node items
    for or_val in get_all(g, id, "sh:or") {
        if let Some(list) = or_val.as_list() {
            let classes: Vec<String> = list
                .iter()
                .filter_map(|item| {
                    item.as_iri().and_then(|bnode_id| {
                        get_one(g, bnode_id, "sh:class")
                            .and_then(|v| v.as_iri())
                            .map(str::to_string)
                    })
                })
                .collect();
            if !classes.is_empty() {
                let mut payload = HashMap::new();
                payload.insert("classes".to_string(), ShaclValue::List(classes));
                constraints.push(ConstraintInfo {
                    path: path.clone(),
                    severity: severity.clone(),
                    message: message.clone(),
                    name: name.clone(),
                    description: description.clone(),
                    component: "sh:OrClassConstraintComponent".to_string(),
                    payload,
                    rule_id: id.to_string(),
                });
            }
            // sh:or with inverse path cardinality
            let inv_items: Vec<_> = list
                .iter()
                .filter_map(|item| item.as_iri())
                .filter(|bnode_id| {
                    g.get(*bnode_id)
                        .is_some_and(|pairs| pairs.iter().any(|(p, _)| p == "sh:path"))
                })
                .collect();
            if !inv_items.is_empty() {
                // Complex inverse cardinality — emit as-is for future handling
                let mut payload = HashMap::new();
                payload.insert(
                    "complex".to_string(),
                    ShaclValue::Str("sh:or+inversePath".to_string()),
                );
                constraints.push(ConstraintInfo {
                    path: path.clone(),
                    severity: severity.clone(),
                    message: message.clone(),
                    name: name.clone(),
                    description: description.clone(),
                    component: "sh:OrInversePathConstraintComponent".to_string(),
                    payload,
                    rule_id: id.to_string(),
                });
            }
        }
    }

    // sh:lessThan
    if let Some(lt_val) = get_one(g, id, "sh:lessThan").and_then(|v| v.as_iri()) {
        let mut payload = HashMap::new();
        payload.insert("lessThan".to_string(), ShaclValue::Str(lt_val.to_string()));
        constraints.push(ConstraintInfo {
            path: path.clone(),
            severity: severity.clone(),
            message: message.clone(),
            name: name.clone(),
            description: description.clone(),
            component: "sh:LessThanConstraintComponent".to_string(),
            payload,
            rule_id: id.to_string(),
        });
    }

    // sh:lessThanOrEquals
    if let Some(lte_val) = get_one(g, id, "sh:lessThanOrEquals").and_then(|v| v.as_iri()) {
        let mut payload = HashMap::new();
        payload.insert(
            "lessThanOrEquals".to_string(),
            ShaclValue::Str(lte_val.to_string()),
        );
        constraints.push(ConstraintInfo {
            path: path.clone(),
            severity: severity.clone(),
            message: message.clone(),
            name: name.clone(),
            description: description.clone(),
            component: "sh:LessThanOrEqualsConstraintComponent".to_string(),
            payload,
            rule_id: id.to_string(),
        });
    }

    // sh:not with sh:class inside → NotClassConstraintComponent
    for not_val in get_all(g, id, "sh:not") {
        if let Some(bnode_id) = not_val.as_iri()
            && let Some(class_val) = get_one(g, bnode_id, "sh:class")
            && let Some(class) = class_val.as_iri()
        {
            let mut payload = HashMap::new();
            payload.insert("class".to_string(), ShaclValue::Str(class.to_string()));
            constraints.push(ConstraintInfo {
                path: path.clone(),
                severity: severity.clone(),
                message: message.clone(),
                name: name.clone(),
                description: description.clone(),
                component: "sh:NotClassConstraintComponent".to_string(),
                payload,
                rule_id: id.to_string(),
            });
        }
    }

    // sh:sparql — emit a marker constraint so the codegen skip reporter can count it.
    // We don't extract the SPARQL query; the constraint is always skipped.
    if !get_all(g, id, "sh:sparql").is_empty() {
        constraints.push(ConstraintInfo {
            path: path.clone(),
            severity: severity.clone(),
            message: message.clone(),
            name: name.clone(),
            description: description.clone(),
            component: "sh:SPARQLConstraintComponent".to_string(),
            payload: HashMap::new(),
            rule_id: id.to_string(),
        });
    }

    // sh:qualifiedValueShape + sh:qualifiedMinCount — "at least N of this
    // property's values satisfy the nested shape". NCP uses it only with a
    // nested sh:in, to assert conformance to one of a set of profile IRIs.
    if let Some(qmin) = get_one(g, id, "sh:qualifiedMinCount").and_then(|v| v.as_int())
        && let Some(shape_id) = get_one(g, id, "sh:qualifiedValueShape").and_then(|v| v.as_iri())
    {
        // The nested shape carries no sh:path of its own; the outer
        // constraint's path is the one that applies.
        let branch = extract_branch_constraints(g, shape_id);
        if !branch.is_empty() {
            let mut payload = HashMap::new();
            payload.insert("qualifiedMinCount".to_string(), ShaclValue::Int(qmin));
            payload.insert("shape".to_string(), ShaclValue::Shapes(vec![branch]));
            constraints.push(ConstraintInfo {
                path: path.clone(),
                severity: severity.clone(),
                message: message.clone(),
                name: name.clone(),
                description: description.clone(),
                component: "sh:QualifiedMinCountConstraintComponent".to_string(),
                payload,
                rule_id: id.to_string(),
            });
        }
    }

    if constraints.is_empty() {
        return None;
    }

    Some(ShapeInfo {
        id: id.to_string(),
        targets: Vec::new(),
        path,
        name,
        description,
        constraints,
        properties: Vec::new(),
        closed: None,
        deactivated: is_deactivated(g, id),
    })
}

/// Extract the path from sh:path on a shape — returns simplified IRI segments.
///
/// Two encodings ride inside the segment strings, both of which consumers must
/// decode:
///
/// - `"^<iri>"` — an `sh:inversePath`, e.g. `"^cim:Terminal.TopologicalNode"`.
/// - `"|<iri>|<iri>|…"` — an `sh:alternativePath`, one segment holding every
///   branch. A branch may itself be inverse, so `"|^nc:A.b|nc:C.d"` is valid.
///
/// Keep both in sync with their consumers — codegen.rs routes on
/// `starts_with('^')`, the bag interpreter on `starts_with('|')`. A mismatch
/// silently degrades every affected constraint into an "attribute not found in
/// hierarchy" skip rather than failing loudly (this happened once already).
pub(super) fn extract_path(g: &Graph, id: &str) -> Vec<String> {
    let val = match get_one(g, id, "sh:path") {
        Some(v) => v,
        None => return Vec::new(),
    };
    match val {
        RdfVal::Iri(iri) if iri.starts_with("_:") => {
            // Blank node — unpack sh:inversePath or sh:alternativePath if present
            if let Some(RdfVal::Iri(inv)) = get_one(g, iri, "sh:inversePath") {
                vec![format!("^{inv}")]
            } else if let Some(alt) = alternative_path(g, iri) {
                vec![alt]
            } else {
                Vec::new()
            }
        }
        RdfVal::Iri(iri) => vec![iri.clone()],
        RdfVal::List(items) => {
            let mut segs = Vec::new();
            for item in items.iter() {
                if let Some(iri) = item.as_iri() {
                    if iri.starts_with("_:") {
                        // Blank-node path element — inverse or alternative.
                        if let Some(RdfVal::Iri(inv)) = get_one(g, iri, "sh:inversePath") {
                            segs.push(format!("^{inv}"));
                        } else if let Some(alt) = alternative_path(g, iri) {
                            segs.push(alt);
                        }
                        // Other blank-node element types (e.g. zero-or-more) are not yet resolved.
                    } else {
                        segs.push(iri.to_string());
                    }
                }
            }
            segs
        }
        _ => Vec::new(),
    }
}

/// Encode an `sh:alternativePath` collection as a single `"|a|b|c"` segment.
///
/// Branches are kept in the order the file writes them, because the message on
/// these shapes enumerates the alternatives in that order and a reordered
/// report would not match it.
fn alternative_path(g: &Graph, bnode_id: &str) -> Option<String> {
    let items = get_one(g, bnode_id, "sh:alternativePath")?.as_list()?;
    let mut branches: Vec<String> = Vec::with_capacity(items.len());
    for item in items {
        let iri = item.as_iri()?;
        if iri.starts_with("_:") {
            // A branch can be an inverse path in its own right.
            match get_one(g, iri, "sh:inversePath") {
                Some(RdfVal::Iri(inv)) => branches.push(format!("^{inv}")),
                _ => return None,
            }
        } else {
            branches.push(iri.to_string());
        }
    }
    if branches.is_empty() {
        return None;
    }
    Some(format!("|{}", branches.join("|")))
}

/// Collect all IRI values for a predicate, including from List objects.
pub(super) fn collect_iri_list(g: &Graph, subj: &str, pred: &str) -> Vec<String> {
    let mut result = Vec::new();
    for val in get_all(g, subj, pred) {
        match val {
            RdfVal::Iri(s) => result.push(s.clone()),
            RdfVal::List(items) => {
                for item in items {
                    if let Some(iri) = item.as_iri() {
                        result.push(iri.to_string());
                    }
                }
            }
            _ => {}
        }
    }
    result
}

/// Collect any sh:PropertyShape IDs nested inside sh:or / sh:and / sh:not / sh:xone.
fn nested_shape_ids(g: &Graph, id: &str) -> Vec<String> {
    let mut result = Vec::new();
    for pred in &["sh:or", "sh:and", "sh:not", "sh:xone"] {
        for val in get_all(g, id, pred) {
            match val {
                RdfVal::List(items) => {
                    for item in items {
                        if let Some(bnode) = item.as_iri() {
                            let is_prop = get_all(g, bnode, RDF_TYPE)
                                .iter()
                                .any(|v| v.as_iri() == Some(SH_PROPERTY_SHAPE));
                            if is_prop {
                                result.push(bnode.to_string());
                            }
                        }
                    }
                }
                RdfVal::Iri(bnode) if bnode.starts_with("_:") => {
                    result.push(bnode.clone());
                }
                _ => {}
            }
        }
    }
    result
}

pub(super) fn get_str(g: &Graph, subj: &str, pred: &str) -> Option<String> {
    get_one(g, subj, pred).and_then(|v| {
        v.as_str()
            .map(str::to_string)
            .or_else(|| v.as_iri().map(|s| s.to_string()))
    })
}

// ---------------------------------------------------------------------------
// Profile manifests
// ---------------------------------------------------------------------------

/// One NCP validation manifest: which profile, and which constraint files it
/// pulls in.
///
/// `NCP/SHACL/Validation/` ships 18 of these, one per profile, and they are the
/// authority on which shapes apply to which profile. CGMES has no equivalent,
/// so its mapping is written out in `cgmes_manifest`.
#[derive(Debug)]
pub struct Manifest {
    /// `dcat:keyword`, the profile code (`"CO"`, `"ER"`, …; `"ALL"` for the
    /// combined manifest).
    pub profile: String,
    /// Base file names of the imported constraint files, extension stripped.
    /// `owl:imports` gives absolute GitHub URLs; only the file name is usable
    /// against a local checkout.
    pub imports: Vec<String>,
}

/// Read one validation manifest.
pub fn import_manifest(path: &Path) -> Result<Manifest, Box<dyn std::error::Error>> {
    let src = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let (graph, _) = parse_turtle(&src)?;

    let mut profile = String::new();
    let mut imports = Vec::new();
    for pairs in graph.values() {
        for (pred, val) in pairs {
            match (pred.as_str(), val) {
                ("dcat:keyword", RdfVal::Str(s)) if profile.is_empty() && !s.is_empty() => {
                    profile = s.clone();
                }
                ("owl:imports", RdfVal::Iri(iri)) => {
                    // An absolute URL that no prefix matched stays wrapped in
                    // angle brackets by `simplify`.
                    let trimmed = iri.trim_start_matches('<').trim_end_matches('>');
                    let file = trimmed.rsplit('/').next().unwrap_or(trimmed);
                    imports.push(file.trim_end_matches(".ttl").to_string());
                }
                _ => {}
            }
        }
    }
    if profile.is_empty() {
        return Err(format!("no dcat:keyword in {}", path.display()).into());
    }
    imports.sort();
    imports.dedup();
    Ok(Manifest { profile, imports })
}
