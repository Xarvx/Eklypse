//! El formato de texto de Valve: `"clave" "valor"` y bloques entre llaves.

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Node {
    pub values: Vec<(String, String)>,
    pub children: Vec<(String, Node)>,
}

impl Node {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.values.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v.as_str())
    }

    pub fn child(&self, key: &str) -> Option<&Node> {
        self.children.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, n)| n)
    }
}

enum Token {
    Text(String),
    Open,
    Close,
}

/// Interpreta lo que pueda: un archivo truncado da un árbol más corto.
pub fn parse(text: &str) -> Node {
    let mut tokens = tokens(text);
    block(&mut tokens, 0)
}

fn block(tokens: &mut impl Iterator<Item = Token>, depth: u32) -> Node {
    let mut node = Node::default();
    let mut key: Option<String> = None;
    while let Some(token) = tokens.next() {
        match (token, key.take()) {
            (Token::Text(value), Some(k)) => node.values.push((k, value)),
            (Token::Text(k), None) => key = Some(k),
            // Un archivo malicioso no debe agotar la pila.
            (Token::Open, _) if depth > 32 => return node,
            (Token::Open, k) => {
                let child = block(tokens, depth + 1);
                node.children.push((k.unwrap_or_default(), child));
            }
            (Token::Close, _) => return node,
        }
    }
    node
}

fn tokens(text: &str) -> impl Iterator<Item = Token> {
    let mut chars = text.chars().peekable();
    std::iter::from_fn(move || {
        loop {
            match chars.next()? {
                '{' => return Some(Token::Open),
                '}' => return Some(Token::Close),
                '"' => {
                    let mut out = String::new();
                    while let Some(c) = chars.next() {
                        match c {
                            '"' => break,
                            '\\' => match chars.next() {
                                Some('n') => out.push('\n'),
                                Some('t') => out.push('\t'),
                                Some(other) => out.push(other),
                                None => break,
                            },
                            c => out.push(c),
                        }
                    }
                    return Some(Token::Text(out));
                }
                '/' if chars.peek() == Some(&'/') => {
                    chars.by_ref().find(|c| *c == '\n');
                }
                c if c.is_whitespace() => {}
                c => {
                    let mut out = String::from(c);
                    while let Some(c) =
                        chars.next_if(|c| !c.is_whitespace() && !matches!(c, '"' | '{' | '}'))
                    {
                        out.push(c);
                    }
                    return Some(Token::Text(out));
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifiesto_de_steam() {
        let node = parse(
            "\"AppState\"\n{\n\t\"appid\"\t\t\"1145360\"\n\t// nota\n\t\"name\" \"Hades \\\"II\\\"\"\n\t\"UserConfig\" { \"language\" \"spanish\" }\n\tsuelto 7\n}",
        );
        let app = node.child("appstate").unwrap();
        assert_eq!(app.get("AppID"), Some("1145360"));
        assert_eq!(app.get("name"), Some("Hades \"II\""));
        assert_eq!(app.child("UserConfig").unwrap().get("language"), Some("spanish"));
        assert_eq!(app.get("suelto"), Some("7"));
    }

    #[test]
    fn rutas_escapadas() {
        let node = parse(r#""0" { "path" "D:\\Juegos\\Steam" }"#);
        assert_eq!(node.child("0").unwrap().get("path"), Some(r"D:\Juegos\Steam"));
    }

    #[test]
    fn la_basura_no_rompe() {
        for text in ["", "}", "{{{", "\"a", "\"a\" \"b\\", "a { b { c"] {
            parse(text);
        }
        parse(&"{".repeat(100_000));
    }
}
