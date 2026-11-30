#[derive(Default, Clone, Debug)]
pub(crate) struct LibraryQuery {
    groups: Vec<Vec<String>>,
}

impl LibraryQuery {
    pub(crate) fn parse(keyword: &str) -> Self {
        let tokens = tokenize_keyword(keyword);
        let mut groups = Vec::new();
        let mut group = Vec::new();
        for token in tokens {
            if !token.quoted && token.text == "OR" {
                if !group.is_empty() {
                    groups.push(group);
                    group = Vec::new();
                }
            } else if !token.text.is_empty() {
                group.push(token.text.to_ascii_lowercase());
            }
        }
        if !group.is_empty() {
            groups.push(group);
        }
        Self { groups }
    }

    pub(crate) fn matches(&self, title: &str) -> bool {
        if self.groups.is_empty() {
            return true;
        }
        let title = title.to_ascii_lowercase();
        self.groups
            .iter()
            .any(|group| group.iter().all(|term| title.contains(term)))
    }
}

struct KeywordToken {
    text: String,
    quoted: bool,
}

fn tokenize_keyword(keyword: &str) -> Vec<KeywordToken> {
    let chars: Vec<char> = keyword.chars().collect();
    let mut remaining_quotes = chars.iter().filter(|&&ch| ch == '"').count();
    let mut tokens = Vec::new();
    let mut text = String::new();
    let mut quoted = false;
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        if ch.is_whitespace() {
            if !text.is_empty() {
                tokens.push(KeywordToken { text, quoted });
                text = String::new();
                quoted = false;
            }
            index += 1;
        } else if ch == '"' {
            remaining_quotes -= 1;
            if remaining_quotes > 0
                && let Some(offset) = chars[index + 1..].iter().position(|&next| next == '"')
            {
                text.extend(chars[index + 1..index + 1 + offset].iter().copied());
                quoted = true;
                remaining_quotes -= 1;
                index += offset + 2;
                continue;
            }
            text.push(ch);
            index += 1;
        } else {
            text.push(ch);
            index += 1;
        }
    }
    if !text.is_empty() {
        tokens.push(KeywordToken { text, quoted });
    }
    tokens
}
