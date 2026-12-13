//! Steam's text format: "key" "value" pairs and "key" { ... } blocks.
#[derive(Debug, PartialEq)]
pub enum Vdf {
    Text(String),
    Block(Vec<(String, Vdf)>),
}

impl Vdf {
    pub fn parse(src: &str) -> Vdf {
        Vdf::Block(block(&mut Tokens(src.trim_start_matches('\u{feff}'))))
    }

    pub fn get(&self, key: &str) -> Option<&Vdf> {
        self.entries().iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v)
    }

    pub fn at(&self, path: &[&str]) -> Option<&Vdf> {
        path.iter().try_fold(self, |v, key| v.get(key))
    }

    pub fn text(&self, key: &str) -> Option<&str> {
        match self.get(key)? {
            Vdf::Text(s) => Some(s),
            Vdf::Block(_) => None,
        }
    }

    pub fn entries(&self) -> &[(String, Vdf)] {
        match self {
            Vdf::Block(list) => list,
            Vdf::Text(_) => &[],
        }
    }
}

enum Token {
    Open,
    Close,
    Text(String),
}

struct Tokens<'a>(&'a str);

impl Iterator for Tokens<'_> {
    type Item = Token;
    fn next(&mut self) -> Option<Token> {
        loop {
            self.0 = self.0.trim_start();
            if self.0.starts_with("//") || self.0.starts_with('[') {
                // comments and [$WIN32] conditions
                self.0 = self.0.split_once('\n').map_or("", |(_, rest)| rest);
                continue;
            }
            let first = self.0.chars().next()?;
            let rest = &self.0[first.len_utf8()..];
            return Some(match first {
                '{' | '}' => {
                    self.0 = rest;
                    if first == '{' { Token::Open } else { Token::Close }
                }
                '"' => {
                    let (mut out, mut chars) = (String::new(), rest.char_indices());
                    self.0 = "";
                    while let Some((i, c)) = chars.next() {
                        match c {
                            '"' => {
                                self.0 = &rest[i + 1..];
                                break;
                            }
                            '\\' => match chars.next() {
                                Some((_, 'n')) => out.push('\n'),
                                Some((_, 't')) => out.push('\t'),
                                Some((_, c)) => out.push(c),
                                None => break,
                            },
                            c => out.push(c),
                        }
                    }
                    Token::Text(out)
                }
                _ => {
                    let end = self.0.find(|c: char| c.is_whitespace() || matches!(c, '{' | '}' | '"')).unwrap_or(self.0.len());
                    let (word, rest) = self.0.split_at(end);
                    self.0 = rest;
                    Token::Text(word.into())
                }
            });
        }
    }
}

type Entries = Vec<(String, Vdf)>;

fn block(tokens: &mut Tokens) -> Entries {
    // An explicit stack, so a damaged file full of braces can't overflow ours.
    let (mut list, mut key) = (Entries::new(), None);
    let mut parents: Vec<(Entries, String)> = vec![];
    for t in tokens {
        match (t, key.take()) {
            (Token::Text(v), Some(k)) => list.push((k, Vdf::Text(v))),
            (Token::Text(k), None) => key = Some(k),
            (Token::Open, k) => parents.push((std::mem::take(&mut list), k.unwrap_or_default())),
            (Token::Close, _) => list = close(list, &mut parents),
        }
    }
    while !parents.is_empty() {
        list = close(list, &mut parents);
    }
    list
}

fn close(list: Entries, parents: &mut Vec<(Entries, String)>) -> Entries {
    let Some((mut parent, name)) = parents.pop() else { return list };
    parent.push((name, Vdf::Block(list)));
    parent
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_library_list() {
        let v = Vdf::parse("\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"C:\\\\Program Files (x86)\\\\Steam\" // main\n\t\t\"apps\" { \"730\" \"1\" }\n\t}\n\t\"1\" { path D:\\\\Games }\n}");
        let libs = v.get("LibraryFolders").unwrap();
        assert_eq!(libs.entries().len(), 2);
        assert_eq!(libs.entries()[0].1.text("path"), Some(r"C:\Program Files (x86)\Steam"));
        assert_eq!(v.at(&["libraryfolders", "0", "apps"]).unwrap().text("730"), Some("1"));
        assert!(libs.entries()[1].1.text("path").is_some());
    }

    #[test]
    fn survives_damaged_files() {
        for s in ["", "}", "}}}\"a\" \"b\"", "\"a", "\"a\" {", "{{{{", "\"a\\"] {
            Vdf::parse(s);
        }
        assert_eq!(Vdf::parse("}}\"a\" \"b\"").text("a"), Some("b"));
    }
}
